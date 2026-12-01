# Seeds canvas_test_$SLOT for developer_keys#index with LTI keys: a dynamic
# registration key (the developer_keys_spec shape), one whose messages use
# the conversions' edge cases, a plain key, and a non-admin user.
require "json"
tag = SecureRandom.hex(4)
base = {
  guid: "6378c81b-5996-4754-b850-5de78e6d22f4",
  client_name: "Test Dynamic Registration",
  client_uri: "https://example.com",
  jwks_uri: "https://example.com/api/registrations/3/jwks",
  initiate_login_uri: "https://example.com/api/registrations/3/login",
  redirect_uris: ["https://example.com/api/registrations/3/launch"],
  scopes: %w[https://purl.imsglobal.org/spec/lti-ags/scope/lineitem https://purl.imsglobal.org/spec/lti-ags/scope/score https://canvas.instructure.com/lti/public_jwk/scope/update],
  logo_uri: "https://example.com/api/apps/1/icon.svg",
  lti_tool_configuration: {
    claims: %w[sub iss name given_name family_name nickname picture email locale],
    custom_parameters: {},
    domain: "example.com",
    messages: [{
      "https://canvas.instructure.com/lti/course_navigation/default_enabled": true,
      type: "LtiResourceLinkRequest",
      icon_uri: "https://example.com/api/apps/1/icon.svg",
      label: "Test Dynamic Registration (Global Navigation)",
      custom_parameters: { foo: "bar", context_id: "$Context.id" },
      placements: ["global_navigation"],
      roles: [],
      target_link_uri: "https://example.com/api/registrations/3/launch?placement=global_navigation"
    }],
    target_link_uri: "https://example.com/api/registrations/3/launch",
    "https://canvas.instructure.com/lti/privacy_level": "public"
  }
}
edge_config = {
  claims: %w[sub name],
  description: "edge tool",
  domain: "edge.example.com",
  "https://canvas.instructure.com/lti/tool_id": "edge-tool",
  "https://canvas.instructure.com/lti/content_migration": { export_format: "json", export_start_url: "https://edge.example.com/export" },
  messages: [
    { type: "LtiResourceLinkRequest", label: "Nav", placements: ["https://canvas.instructure.com/lti/course_navigation", "ContentArea", "not_a_placement"],
      "https://canvas.instructure.com/lti/course_navigation/default_enabled": false,
      "https://canvas.instructure.com/lti/visibility": "admins",
      "https://canvas.instructure.com/lti/display_type": "new_window",
      "https://canvas.instructure.com/lti/launch_width": "500px", "https://canvas.instructure.com/lti/launch_height": 300 },
    { type: "LtiDeepLinkingRequest", label: "Editor", placements: ["RichTextEditor", "assignment_edit"],
      "https://canvas.instructure.com/lti/visibility": "nobody", "https://canvas.instructure.com/lti/display_type": "borderless",
      "https://canvas.instructure.com/lti/launch_width": 640.7, target_link_uri: "https://edge.example.com/dl" },
    { type: "LtiResourceLinkRequest", label: "No placements" },
    { type: "LtiEulaRequest", target_link_uri: "https://edge.example.com/eula", custom_parameters: { a: "b" } }
  ],
  target_link_uri: "https://edge.example.com/launch"
}
# developer keys list only for the domain root account: one set of keys in
# Account.default, the same list for both servers; earlier runs' keys deleted
root = Account.default
DeveloperKey.where(account: root).where.not(workflow_state: "deleted").each(&:destroy)
root.enable_feature!(:lti_deactivate_registrations)
admin = User.create!(name: "DK Admin")
admin.pseudonyms.create!(unique_id: "dk_a_#{tag}@example.com", account: root)
root.account_users.create!(user: admin)
other = User.create!(name: "DK Other")
other.pseudonyms.create!(unique_id: "dk_o_#{tag}@example.com", account: root)
mk = lambda do |attrs, name, raw_config = nil|
  dk = DeveloperKey.create!(account: root, is_lti_key: true, public_jwk_url: attrs[:jwks_uri], name:, redirect_uris: attrs[:redirect_uris],
                            scopes: attrs[:scopes])
  ims = Lti::IMS::Registration.create!(attrs.merge(developer_key: dk, lti_registration: dk.lti_registration))
  # values the schema now rejects, as older rows may hold them
  ims.update_column(:lti_tool_configuration, raw_config) if raw_config
  ims.lti_registration.update(name: ims.client_name)
  dk
end
k1 = mk.call(base, "Unnamed tool")
k2 = mk.call(base.merge(client_name: "Edge", logo_uri: nil, guid: nil, contacts: ["a@example.com"]), "Edge", edge_config)
plain = DeveloperKey.create!(account: root, name: "plain")
out = { root: root.id, a: admin.pseudonyms.first.id, o: other.pseudonyms.first.id, keys: [k1.global_id, k2.global_id, plain.global_id] }
puts JSON.generate(out)
