# Gate 1 (lti-b): developer_keys#index for LTI 1.3 keys installed by pasting
# JSON (Lti::Registration#manual_configuration): a full configuration, a
# minimal one (nil columns), and a plain key; earlier runs' keys deleted.
require "json"
tag = SecureRandom.hex(4)
root = Account.default
DeveloperKey.where(account: root).where.not(workflow_state: "deleted").each(&:destroy)
admin = User.create!(name: "DK Admin")
admin.pseudonyms.create!(unique_id: "dk_a_#{tag}@example.com", account: root)
root.account_users.create!(user: admin)
other = User.create!(name: "DK Other")
other.pseudonyms.create!(unique_id: "dk_o_#{tag}@example.com", account: root)
mk = lambda do |name, attrs|
  dk = DeveloperKey.create!(account: root, is_lti_key: true, public_jwk_url: "https://m.example.com/jwks", name:,
                            redirect_uris: ["https://m.example.com/launch"], scopes: attrs[:scopes] || [])
  reg = dk.lti_registration || Lti::Registration.create!(account: root, name:, developer_key: dk)
  Lti::ToolConfiguration.create!(attrs.merge(developer_key: dk, lti_registration: reg))
  dk
end
full = mk.call("Manual full", {
  title: "Manual Tool", description: "pasted JSON", domain: "m.example.com", tool_id: "manual-tool",
  privacy_level: "public", target_link_uri: "https://m.example.com/launch",
  oidc_initiation_url: "https://m.example.com/login", oidc_initiation_urls: { "us-east-1" => "https://m.example.com/login-east" },
  public_jwk_url: "https://m.example.com/jwks", custom_fields: { "foo" => "bar", "ctx" => "$Context.id" },
  scopes: %w[https://purl.imsglobal.org/spec/lti-ags/scope/lineitem https://purl.imsglobal.org/spec/lti-nrps/scope/contextmembership.readonly],
  redirect_uris: ["https://m.example.com/launch"],
  launch_settings: { "icon_url" => "https://m.example.com/icon.png", "text" => "Manual", "selection_height" => 500 },
  placements: [{ "placement" => "course_navigation", "message_type" => "LtiResourceLinkRequest", "text" => "Nav", "default" => "disabled" },
               { "placement" => "editor_button", "message_type" => "LtiDeepLinkingRequest", "target_link_uri" => "https://m.example.com/dl" }]
})
min = mk.call("Manual min", {
  title: "Min", target_link_uri: "https://min.example.com/launch", oidc_initiation_url: "https://min.example.com/login",
  public_jwk_url: "https://min.example.com/jwks", launch_settings: {}, placements: []
})
plain = DeveloperKey.create!(account: root, name: "plain")
puts JSON.generate({ root: root.id, a: admin.pseudonyms.first.id, o: other.pseudonyms.first.id, keys: [full.global_id, min.global_id, plain.global_id] })
