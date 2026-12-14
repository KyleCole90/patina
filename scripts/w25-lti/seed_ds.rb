# frozen_string_literal: true

# Gate 1 seed for w25 lti `ds` (slot 14): live events subscriptions.
# Advantage tokens for a key with a tool in the root account and for one
# without; LTI 2 tool proxies with the webhooks service and all, one or no
# webhook capabilities, and one whose product family has no key.
require "json"
require "timecop"
root = Account.default
tag = SecureRandom.hex(3)
# the requests run at 2026-05-04T12:00:00Z
issued = Time.zone.parse("2026-05-04T11:00:00Z")
now = issued.to_i
ds = %w[create show update list destroy].map { |x| "https://canvas.instructure.com/lti/data_services/scope/#{x}" }
mint = lambda do |dk, scopes|
  Canvas::Security.create_jwt({ iss: Canvas::Security.config["lti_iss"], sub: dk.global_id, aud: "http://www.example.com/login/oauth2/token",
                                iat: now, exp: now + 36_000, jti: SecureRandom.uuid, scopes: scopes.join(" ") })
end
admin = User.create!(name: "ds admin #{tag}")
root.account_users.create!(user: admin)
nobody = User.create!(name: "ds nobody #{tag}")
config = { title: "ds #{tag}", description: "ds", target_link_uri: "http://ds.example.com/launch",
           oidc_initiation_url: "http://ds.example.com/login", public_jwk_url: "http://ds.example.com/jwks",
           redirect_uris: ["http://ds.example.com/launch"], scopes: ds, domain: "ds.example.com", privacy_level: "public",
           launch_settings: { text: "ds" }, placements: [{ placement: "link_selection", message_type: "LtiResourceLinkRequest" }] }
reg = Lti::CreateRegistrationService.call(account: root, created_by: admin, registration_params: { name: "ds #{tag}" },
                                          configuration_params: config, overlay_params: {},
                                          developer_key_params: { is_lti_key: true, public_jwk_url: "http://ds.example.com/jwks", name: "ds #{tag}", scopes: ds })
Lti::AccountBindingService.call(account: root, registration: reg, user: admin, workflow_state: :on)
reg.deployments.first.context_controls.first&.update!(available: true)
bare = DeveloperKey.create!(name: "ds bare #{tag}", account: root, scopes: ds)
binding = bare.developer_key_account_bindings.find_or_initialize_by(account: root)
binding.update!(workflow_state: "on")

course = root.courses.create!(name: "ds #{tag}", workflow_state: "available")
asg = course.assignments.create!(title: "ds a", points_possible: 1)
sub_account = root.sub_accounts.create!(name: "ds sub #{tag}")

grant_all = "vnd.instructure.webhooks.root_account.all"
proxy = lambda do |caps, with_key: true|
  dk = with_key ? DeveloperKey.create!(name: "ds lti2 #{tag}", account: root) : nil
  pf = Lti::ProductFamily.create!(vendor_code: "v#{SecureRandom.hex(3)}", product_code: "p", vendor_name: "V", root_account: root, developer_key: dk)
  ims = IMS::LTI::Models::ToolProxy.new
  ims.security_contract = IMS::LTI::Models::SecurityContract.new(
    tool_service: IMS::LTI::Models::RestServiceProfile.new(service: "http://example.com/endpoint#vnd.Canvas.webhooksSubscription", action: %w[POST GET PUT DELETE])
  )
  ims.enabled_capability = caps
  tp = Lti::ToolProxy.create!(context: root, guid: SecureRandom.uuid, shared_secret: "s", product_family: pf, product_version: "1",
                              workflow_state: "active", raw_data: ims.as_json, lti_version: "1")
  Lti::ToolProxyBinding.create!(context: root, tool_proxy: tp, enabled: true)
  Timecop.freeze(issued) { Lti::OAuth2::AccessToken.create_jwt(aud: ["www.example.com"], sub: tp.guid).to_s }
end

puts JSON.generate({
                     root: root.id, root_uuid: root.uuid, sub_uuid: sub_account.uuid, ctx: root.reload.lti_context_id || Lti::V1p1::Asset.opaque_identifier_for(root),
                     asg: asg.id, admin: admin.id, nobody: nobody.id,
                     tok: mint.call(reg.developer_key, ds), bare: mint.call(bare, ds), weak: mint.call(bare, ds.take(1)),
                     all: proxy.call([grant_all]), one: proxy.call(["vnd.instructure.webhooks.assignment.submission_created"]),
                     none: proxy.call([]), nokey: proxy.call([grant_all], with_key: false)
                   })
