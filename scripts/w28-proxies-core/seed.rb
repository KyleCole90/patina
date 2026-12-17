# Run after w24-grading/seed.rb with its JSON output path as ARGV[0].
root = Account.default
teacher = User.find_by!(name: "Teacher One")
ids = JSON.parse(File.read(ARGV.fetch(0)))
[true, false].each do |allow|
  scopes = ["url:GET|/api/v1/courses"]
  key = root.developer_keys.create!(require_scopes: true, allow_includes: allow, scopes:, name: "Includes #{allow}")
  key.developer_key_account_bindings.find_or_initialize_by(account: root).update!(workflow_state: "on")
  ids["token_#{allow}"] = AccessToken.create!(user: teacher, developer_key: key, scopes:).full_token
end
store = EnhancedCookieStore.new(Rails.application, Rails.application.config.session_options.merge(secret: ENV.fetch("CANVAS_SESSION_SECRET")))
Timecop.freeze(Time.utc(2026, 5, 4, 11, 59)) do
  { stale: {}, cas: { "cas_session" => "core-ticket" },
    oidc: { "oidc_id_token_iss" => "issuer", "oidc_id_token_sid" => "core-id" } }.each do |name, attrs|
    data = attrs.merge("session_id" => SecureRandom.hex(16))
    ids["#{name}_cookie"] = "_normandy_session=#{Rack::Utils.escape(store.send(:marshal, data, expire_after: 1.day))}"
  end
  ids["logout_keys"] = [Pseudonym.cas_ticket_key("core-ticket"), Pseudonym.oidc_session_key("issuer", nil, "core-id")]
  User.find_by!(name: "Student One").update_column(:last_logged_out, Time.now + 30)
end
PluginSetting.create!(name: "respondus_soap_endpoint", settings: { enabled: "true" })
# The test harness uses this signing key when X-Canvas-Test-Rcs-Host is present.
secret = "astringthatisactually32byteslong"
CanvasSecurity.define_singleton_method(:services_signing_secret) { secret }
CanvasSecurity.define_singleton_method(:services_encryption_secret) { secret }
Timecop.freeze(Time.utc(2026, 5, 4, 12)) do
  foreign = 876_543 * Shard::IDS_PER_SHARD + teacher.id
  { local: { sub: teacher.global_id }, foreign: { sub: foreign },
    masquerade: { sub: teacher.global_id, masq_sub: foreign } }.each do |name, claims|
    token = CanvasSecurity::ServicesJwt.generate(claims, base64: false, symmetric: true)
    wrapper = Canvas::Security.create_jwt({ iss: "other service", user_token: token }, nil, secret)
    ids["jwt_#{name}"] = Canvas::Security.base64_encode(wrapper)
  end
end
puts ids.to_json
