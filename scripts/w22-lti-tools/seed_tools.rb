PluginSetting.create!(name: "app_center", settings: { "base_url" => "http://127.0.0.1:1", "token" => "fixture" }, disabled: false)
course.update_column(:sis_source_id, "tools-course")
url = "https://example.org/launch"
legacy = course.context_external_tools.create!(name: "Legacy", url:, consumer_key: "key", shared_secret: "secret")
dk = DeveloperKey.create!(account: root, is_lti_key: true, name: "LTI Tool", public_jwk_url: "https://other.example/jwks",
                          redirect_uris: ["https://other.example/launch"], scopes: ["https://purl.imsglobal.org/spec/lti-ags/scope/lineitem"])
dk.developer_key_account_bindings.first.update!(workflow_state: "on")
ims = Lti::IMS::Registration.create!(
  client_name: "Test IMS", initiate_login_uri: "https://other.example/login",
  jwks_uri: dk.public_jwk_url, redirect_uris: dk.redirect_uris, scopes: dk.scopes,
  lti_tool_configuration: {
    claims: %w[sub name], domain: "other.example", target_link_uri: dk.redirect_uris.first,
    messages: [{ type: "LtiResourceLinkRequest", placements: ["course_navigation"] }]
  },
  developer_key: dk, lti_registration: dk.lti_registration, guid: SecureRandom.uuid
)
modern = dk.lti_registration.new_external_tool(course, current_user: admin)
group = course.groups.create!(name: "Tools group")
group.add_user(s1)
root.enable_feature!(:horizon_course_setting)
horizon = root.courses.create!(name: "Horizon", workflow_state: "available")
horizon.update!(horizon_course: true)
career = horizon.context_external_tools.create!(name: "Career", url:, consumer_key: "key", shared_secret: "secret")
duration = career.create_estimated_duration!(minutes: 10)
upgrade = root.courses.create!(name: "Upgrade", workflow_state: "available")
upgrade.context_external_tools.create!(name: "Upgrade from 1.1", url: "https://other.example/launch",
                                       consumer_key: "upgrade", shared_secret: "demo")
ExternalToolCollaboration.create!(context: upgrade, user_id: admin.id, collaboration_type: "Example", title: "Shared",
                                  document_id: "example-1", url: "https://other.example/launch")
family = Lti::ProductFamily.create!(vendor_code: "lti-tools", product_code: "example", vendor_name: "Example",
                                    vendor_description: "Example", website: "https://example.org",
                                    vendor_email: "contact@example.org", root_account: root)
proxy = Lti::ToolProxy.create!(context: course, guid: SecureRandom.uuid, shared_secret: "s", product_version: "1.0",
                               lti_version: "LTI-2p0", product_family: family, workflow_state: "active",
                               name: "Example & Sample", description: "<tool>", raw_data: { enabled_capability: [] })
puts JSON.generate(proxy: proxy.id, guid: proxy.guid, upgrade: upgrade.id, horizon: horizon.id, career: career.id, duration: duration.id, group: group.id, root: root.id, course: course.id, key: key.id, dk: dk.global_id, legacy: legacy.id, modern: modern.id,
                   admin_p: admin_p.id, teacher_p: teacher_p.id, s1_p: s1_p.id)
