# frozen_string_literal: true

# w24 auth-routes: discovery settings only raw writes can store, odd MFA and
# SOC2 settings, a voided remember-me user, LDAP hosts, SAML entity ids
def canvas_root(name)
  a = Account.create!(name:)
  a.authentication_providers.create!(auth_type: "canvas")
  a
end
dint = canvas_root("Disco Int")
dint.settings[:auth_discovery_url] = 5
dint.save!(validate: false)
dtrue = canvas_root("Disco True")
dtrue.settings[:auth_discovery_url] = true
dtrue.save!(validate: false)
dfloat = canvas_root("Disco Float")
dfloat.settings[:auth_discovery_url] = 1.5
dfloat.save!(validate: false)
dfalse = canvas_root("Disco False")
dfalse.settings[:auth_discovery_url] = false
dfalse.save!(validate: false)
mb = canvas_root("Mfa Bogus")
mb.settings[:mfa_settings] = "bogus"
mb.save!
make_user(mb, "Bogus Mfa")
mo = canvas_root("Mfa Optional")
mo.settings[:mfa_settings] = :optional
mo.save!
mixed, = make_user(mo, "Mixed Mfa")
mixed.pseudonyms.create!(account: mb, unique_id: "mixed.mfa@example.com", password: "password123", password_confirmation: "password123")
terms = canvas_root("Terms Root")
TermsOfService.where(account: terms).update_all(terms_type: "default", passive: false)
make_user(terms, "Terms User")
Setting.set("SOC2_start_date", "nonsense")
void_user, = make_user(root, "Void User")
void_user.update_columns(last_logged_out: Time.utc(2026, 12, 10, 13))
plain_token = user.access_tokens.create!(purpose: "w24")
ldt = canvas_root("Ldap Test")
[[nil, nil], ["localhost", nil], ["localhost", 70_000], ["localhost", -1], ["", 389], ["nonexistent.invalid", 389]].each do |h, pt|
  ap = AuthenticationProvider::LDAP.create!(account: ldt, auth_host: "localhost", auth_port: 389)
  ap.update_columns(auth_host: h, auth_port: pt)
end
saml_roots = { saml_unset: nil, saml_int: 5, saml_sym: :custom, saml_str: "https://e.example.com/x" }.to_h do |k, v|
  a = canvas_root(k.to_s)
  AuthenticationProvider::SAML.create!(account: a, idp_entity_id: "https://idp.example.com", log_in_url: "https://idp.example.com/sso")
  unless v.nil?
    a.settings[:saml_entity_id] = v
    a.save!
  end
  [k, a.id]
end
gh = PluginSetting.new(name: "github", settings: { client_id: "gh-id", client_secret: "gh-secret" })
gh.save!
delroot = canvas_root("Deleted Root")
delroot.update_columns(workflow_state: "deleted")
ids.merge!(delroot: delroot.id, dint: dint.id, dtrue: dtrue.id, dfloat: dfloat.id, dfalse: dfalse.id, mb: mb.id, mo: mo.id, terms: terms.id,
           plain_token: plain_token.full_token, ldt: ldt.id, **saml_roots)
