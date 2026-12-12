# Run after seed.rb to exercise the stored configurations read by developer_keys#index.
root.update_column(:sis_source_id, "dk-root")
root.enable_feature!(:lti_deactivate_registrations)
Account.site_admin.enable_feature!(:modify_site_admin_developer_keys_permission)
base = {
  client_name: "Tool", initiate_login_uri: "https://example.org/login",
  jwks_uri: "https://example.org/jwks", redirect_uris: ["https://example.org/launch"],
  scopes: %w[https://purl.imsglobal.org/spec/lti-ags/scope/lineitem],
  lti_tool_configuration: {
    claims: %w[sub name], domain: "example.org", target_link_uri: "https://example.org/launch",
    messages: [{ type: "LtiResourceLinkRequest", placements: ["course_navigation"] }]
  }
}
configs = {}
make = lambda do |name, attrs|
  dk = DeveloperKey.create!(account: root, is_lti_key: true, name:, public_jwk_url: base[:jwks_uri],
                            redirect_uris: base[:redirect_uris], scopes: base[:scopes])
  configs[name] = dk.id
  next dk unless attrs
  ims = Lti::IMS::Registration.create!(**base, developer_key: dk, lti_registration: dk.lti_registration, guid: SecureRandom.uuid)
  ims.update_column(:lti_tool_configuration, base[:lti_tool_configuration].merge(attrs))
  ims
end
make.call("no config", nil)
overlay = make.call("overlay", {})
Lti::Overlay.create!(registration: overlay.lti_registration, account: root, updated_by: admin,
                     data: { title: "Overlaid title", disabled_placements: ["course_navigation"] })
make.call("without registration", {}).update_column(:lti_registration_id, nil)
make.call("claims string", { claims: "name email" })
make.call("claims hash", { claims: { picture: false } })
make.call("claims number", { claims: 2 })
make.call("messages number", { messages: 42 })
make.call("messages string", { messages: "oops" })
make.call("messages hash", { messages: { a: 1 } })
make.call("message number", { messages: [42] })
make.call("message string", { messages: ["weird"] })
make.call("message nil", { messages: [nil] })
make.call("placement string", { messages: [{ placements: "course_navigation" }] })
make.call("placement number", { messages: [{ placements: [1] }] })
make.call("width separators", { messages: [{ "https://canvas.instructure.com/lti/launch_width": "  +1_234_5pixels" }] })
make.call("width bool", { messages: [{ "https://canvas.instructure.com/lti/launch_width": true }] })
make.call("config list", {}).update_column(:lti_tool_configuration, [])
make.call("config string", {}).update_column(:lti_tool_configuration, "broken")
invalid = {}
{
  "missing public key" => { public_jwk_url: nil },
  "invalid public key" => { public_jwk: { alg: "invalid" } },
  "flag conflict" => { force_token_reuse: true, auto_expire_tokens: true },
  "invalid client type" => { client_type: "unknown" },
  "invalid flows" => { authorized_flows: ["service_user_client_credentials"] * 2 },
  "invalid URLs" => { public_jwk_url: "http://host:a", oidc_initiation_url: "https://host:b" }
}.each do |name, attrs|
  dk = DeveloperKey.create!(account: root, name:, is_lti_key: true, public_jwk_url: base[:jwks_uri])
  dk.update_columns(attrs)
  invalid[name] = dk.id
end
puts JSON.generate(invalid:, default_key: default_key.id, root: root.id, admin_p: admin_p.id, teacher_p: teacher_p.id, configs:)
