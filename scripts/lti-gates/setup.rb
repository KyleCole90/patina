# Gate 1 fixtures for lti-gates (wave 18), one set per server so writes on
# one side never touch the other's rows. Each set: a new root account with
# lti_registrations_next on, a sub-account, a course, an admin, a teacher, a
# student and an outsider (each with an API token), a registration deployed
# in the root (Lti::CreateRegistrationService) plus a second deployment in
# the sub-account, context controls, and resource links of every type.
require "json"
tag = SecureRandom.hex(4)
default = Account.default
# `used!` now, so the first request does not write last_used_at
token = ->(u) { u.access_tokens.create!(purpose: "lti-gates gate 1").tap(&:used!).full_token }
person = lambda do |name|
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "#{name.downcase.tr(" ", "_")}_#{tag}_#{SecureRandom.hex(3)}@example.com", account: default, password: "asdfasdf1", password_confirmation: "asdfasdf1")
  u
end
# ids under 100 aren't renamed by gate.py's namer; start small sequences at 1000
%w[lti_tool_configurations lti_resource_links lti_registrations lti_context_controls lti_overlays lti_registration_history_entries lti_registration_account_bindings].each do |t|
  seq = ActiveRecord::Base.connection.select_value("SELECT pg_get_serial_sequence('public.#{t}', 'id')")
  ActiveRecord::Base.connection.execute("SELECT setval('#{seq}', GREATEST(nextval('#{seq}'), 1000))")
end
out = {}
%w[rails rust].each do |side|
  root = Account.create!(name: "LG root #{tag}")
  root.enable_feature!(:lti_registrations_next)
  sub = root.sub_accounts.create!(name: "LG sub")
  subsub = sub.sub_accounts.create!(name: "LG subsub")
  course = root.courses.create!(name: "LG course", workflow_state: "available")
  sub_course = sub.courses.create!(name: "LG sub course", workflow_state: "available")
  admin = person.call("LG Admin")
  root.account_users.create!(user: admin)
  teacher = person.call("LG Teacher")
  course.enroll_teacher(teacher, enrollment_state: "active")
  student = person.call("LG Student")
  course.enroll_student(student, enrollment_state: "active")
  outsider = person.call("LG Outsider")
  config = { title: "LG tool", description: "LG", target_link_uri: "https://lg.example.com/launch",
             oidc_initiation_url: "https://lg.example.com/login", public_jwk_url: "https://lg.example.com/jwks",
             redirect_uris: ["https://lg.example.com/launch"], scopes: [], domain: "lg.example.com", privacy_level: "public",
             launch_settings: { text: "LG" }, placements: [{ placement: "course_navigation", message_type: "LtiResourceLinkRequest" }] }
  reg = Lti::CreateRegistrationService.call(account: root, created_by: admin, registration_params: { name: "LG reg #{tag}" },
                                            configuration_params: config, overlay_params: {},
                                            developer_key_params: { is_lti_key: true, public_jwk_url: "https://lg.example.com/jwks", name: "LG", scopes: [] })
  tool = reg.deployments.first
  sub_tool = reg.new_external_tool(sub)
  ctl_sub = Lti::ContextControlService.create_or_update({ account_id: sub.id, deployment_id: tool.id, registration_id: reg.id, available: false, workflow_state: :active, created_by: admin, updated_by: admin })
  ctl_course = Lti::ContextControlService.create_or_update({ course_id: sub_course.id, deployment_id: tool.id, registration_id: reg.id, available: true, workflow_state: :active, created_by: admin, updated_by: admin })
  ctl_subsub = Lti::ContextControlService.create_or_update({ account_id: subsub.id, deployment_id: sub_tool.id, registration_id: reg.id, available: true, workflow_state: :active, created_by: admin, updated_by: admin })
  primary = tool.context_controls.find_by(account_id: root.id)
  primary.update!(available: true)
  # resource links
  asg = course.assignments.create!(title: "LG a", points_possible: 10, submission_types: "external_tool",
                                   external_tool_tag_attributes: { url: tool.url, content: tool }, workflow_state: "published")
  asg_rl = Lti::ResourceLink.create!(context: asg, context_external_tool: tool, url: tool.url, title: "asg link")
  mod = course.context_modules.create!(name: "LG module")
  mi_rl = Lti::ResourceLink.create_with(course, tool, nil, "#{tool.url}/mi", "module item link")
  mi = ContentTag.create!(context: course, context_module: mod, tag_type: :context_module, content: tool, url: tool.url, associated_asset: mi_rl)
  co_rl = Lti::ResourceLink.create_with(course, tool, { "a" => "b" }, nil, "collab link")
  ExternalToolCollaboration.create!(title: "collab", user: admin, url: tool.url, context: course, resource_link_lookup_uuid: co_rl.lookup_uuid)
  rc_rl = Lti::ResourceLink.create_with(course, tool, { "zz" => "1", "b" => "2" }, "#{tool.url}/rc", "rich content link")
  rc2_rl = Lti::ResourceLink.create_with(course, tool, nil, nil, "rich content 2")
  del_rl = Lti::ResourceLink.create_with(course, tool, nil, nil, "deleted link")
  del_rl.destroy
  other_course = root.courses.create!(name: "LG other course", workflow_state: "available")
  other_rl = Lti::ResourceLink.create_with(other_course, tool, nil, nil, "other course link")
  # registrations: a second one with an overlay, one in another root account
  reg.manual_configuration.update!(unified_tool_id: "lg-utid-#{tag}-#{side}")
  config2 = config.merge(title: "LG second", launch_settings: { text: "LG2", icon_url: "https://lg.example.com/base.png" })
  reg2 = Lti::CreateRegistrationService.call(account: root, created_by: teacher, registration_params: { name: "LG second #{tag}", admin_nickname: "nick", vendor: "Acme" },
                                             configuration_params: config2, overlay_params: {},
                                             developer_key_params: { is_lti_key: true, public_jwk_url: "https://lg.example.com/jwks", name: "LG2", scopes: [] })
  overlay2 = Lti::Overlay.create!(registration: reg2, account: root, updated_by: admin,
                       data: { title: "Overlaid", icon_url: "https://lg.example.com/over.png", placements: { course_navigation: { text: "Nav" } }, disabled_placements: ["course_navigation"] })
  other_root = Account.create!(name: "LG other root #{tag}")
  other_reg = Lti::CreateRegistrationService.call(account: other_root, created_by: admin, registration_params: { name: "LG other #{tag}" },
                                                  configuration_params: config, overlay_params: {},
                                                  developer_key_params: { is_lti_key: true, public_jwk_url: "https://lg.example.com/jwks", name: "LG3", scopes: [] })
  links = Lti::ResourceLink.where(context: [course, course.assignments]).active.order(:created_at, :id).to_a
  bm = ->(l) { "bookmark:" + JSONToken.encode([l.created_at.utc.iso8601(6), l.id]) }
  out[side] = {
    root: root.id, sub: sub.id, subsub: subsub.id, course: course.id, sub_course: sub_course.id, other_course: other_course.id,
    admin_tok: token.call(admin), teacher_tok: token.call(teacher), student_tok: token.call(student), outsider_tok: token.call(outsider),
    admin: admin.id, teacher: teacher.id, student: student.id, outsider: outsider.id,
    reg: reg.id, tool: tool.id, sub_tool: sub_tool.id, ctl_sub: ctl_sub.id, ctl_course: ctl_course.id, ctl_subsub: ctl_subsub.id, ctl_primary: primary.id,
    asg: asg.id, asg_rl: asg_rl.id, mi_rl: mi_rl.id, mi: mi.id, co_rl: co_rl.id, rc_rl: rc_rl.id, rc2_rl: rc2_rl.id, del_rl: del_rl.id, other_rl: other_rl.id,
    rc_lookup: rc_rl.lookup_uuid, rc_rluuid: rc_rl.resource_link_uuid, del_lookup: del_rl.lookup_uuid, mi_lookup: mi_rl.lookup_uuid,
    tool_url: tool.url, page2: bm.call(links[1]),
    reg2: reg2.id, other_reg: other_reg.id, key: reg.developer_key.global_id, other_key: other_reg.developer_key.global_id,
    utid: "lg-utid-#{tag}-#{side}", overlay2: overlay2.id, key2: reg2.developer_key.global_id,
    reg_mc: reg.manual_configuration.id, reg2_mc: reg2.manual_configuration.id, other_mc: other_reg.manual_configuration.id,
    asg_auto_rl: asg.lti_resource_links.where.not(id: asg_rl.id).pick(:id),
  }
end
puts JSON.generate(out)
