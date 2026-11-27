# frozen_string_literal: true

require "json"
require "securerandom"

root = Account.default
pf = Lti::ProductFamily.create!(
  vendor_code: "ts_vendor_#{SecureRandom.hex(4)}",
  product_code: "ts_prod_#{SecureRandom.hex(4)}",
  vendor_name: "Acme",
  root_account: root
)
raw_data = {
  "@context" => ["http://purl.imsglobal.org/ctx/lti/v2/ToolProxy"],
  "@type" => "ToolProxy",
  "lti_version" => "LTI-2p0",
  "security_contract" => {
    "shared_secret" => "super_secret_123",
    "tool_service" => [
      {
        "@type" => "RestServiceProfile",
        "service" => "http://example.com/profile#ToolProxySettings",
        "action" => %w[GET PUT]
      },
      {
        "@type" => "RestServiceProfile",
        "service" => "http://example.com/profile#ToolProxyBindingSettings",
        "action" => %w[GET PUT]
      },
      {
        "@type" => "RestServiceProfile",
        "service" => "http://example.com/profile#LtiLinkSettings",
        "action" => %w[GET PUT]
      }
    ]
  }
}
tp = Lti::ToolProxy.create!(
  context: root,
  guid: SecureRandom.uuid,
  shared_secret: "super_secret_123",
  product_family: pf,
  product_version: "1",
  workflow_state: "active",
  raw_data: raw_data,
  lti_version: "LTI-2p0"
)
disabled_tp = Lti::ToolProxy.create!(
  context: root,
  guid: SecureRandom.uuid,
  shared_secret: "disabled_secret",
  product_family: pf,
  product_version: "1",
  workflow_state: "disabled",
  raw_data: raw_data,
  lti_version: "LTI-2p0"
)
link_ts = Lti::ToolSetting.create!(
  tool_proxy: tp,
  context: root,
  resource_link_id: "res-link-1",
  custom: { "link" => "setting", "a" => 1, "b" => 2, "c" => 3 }
)
binding_ts = Lti::ToolSetting.create!(
  tool_proxy: tp,
  context: root,
  custom: { "binding" => "setting", "a" => 1, "b" => 2, "d" => 4 }
)
proxy_ts = Lti::ToolSetting.create!(
  tool_proxy: tp,
  custom: { "proxy" => "setting", "a" => 1, "c" => 3, "d" => 4 }
)
upd_ts = Lti::ToolSetting.create!(
  tool_proxy: tp,
  context: root,
  resource_link_id: "res-link-upd",
  custom: { "orig" => "val" }
)

bearer_jwt = Lti::OAuth2::AccessToken.create_jwt(aud: "www.example.com", sub: tp.guid).to_s
disabled_jwt = Lti::OAuth2::AccessToken.create_jwt(aud: "www.example.com", sub: disabled_tp.guid).to_s

puts JSON.generate(
  root_id: root.id,
  tp_guid: tp.guid,
  tp_secret: tp.shared_secret,
  disabled_guid: disabled_tp.guid,
  bearer_jwt: bearer_jwt,
  disabled_jwt: disabled_jwt,
  link_id: link_ts.id,
  binding_id: binding_ts.id,
  proxy_id: proxy_ts.id,
  upd_id: upd_ts.id
)
