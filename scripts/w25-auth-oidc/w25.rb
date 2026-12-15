# w24 auth-routes round 2: OIDC against the fake provider at w25-idp-4
# (rust/scripts/w24-auth-routes/idp.py). One root per client: basic auth,
# post auth with an unknown_user_url, and userinfo by email.
IDP = "http://w25-idp-4:8080"
def oidc_root(name, client_id, secret, token_host: IDP, **settings)
  a = Account.create!(name:)
  a.authentication_providers.create!(auth_type: "canvas")
  aac = AuthenticationProvider::OpenIDConnect.create!(account: a, client_id:, client_secret: secret,
                                                       authorize_url: "#{IDP}/authorize", token_url: "#{token_host}/token",
                                                       issuer: IDP, **settings)
  [a, aac]
end
def oidc_user(root, aac, uid, name = uid)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: uid, authentication_provider: aac)
  [u, p]
end
oroot, oaac = oidc_root("Oidc Root", "oidc-c", "sek", token_endpoint_auth_method: "client_secret_basic")
oidc_user(oroot, oaac, "oidc.user")
mfa, = oidc_user(oroot, oaac, "oidc.mfa")
mfa.otp_secret_key = "JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP"
mfa.save!
gone, = oidc_user(oroot, oaac, "oidc.gone")
gone.update_columns(workflow_state: "deleted")
_, susp = oidc_user(oroot, oaac, "oidc.susp")
susp.update_columns(workflow_state: "suspended")
# a canvas pseudonym with the same unique_id is not this provider's
User.create!(name: "Nobody").pseudonyms.create!(account: oroot, unique_id: "nobody", password: "password123", password_confirmation: "password123")
proot, paac = oidc_root("Oidc Post Root", "oidc-p", "pek", token_endpoint_auth_method: "client_secret_post")
proot.settings[:unknown_user_url] = "https://help.example.com/unknown?x=1"
proot.save!
oidc_user(proot, paac, "oidc.user")
uroot, uaac = oidc_root("Oidc Userinfo Root", "oidc-u", "uek", login_attribute: "email", userinfo_endpoint: "#{IDP}/userinfo")
oidc_user(uroot, uaac, "oidc.mail@example.com")
# cp24: JIT provisioning, with the IdP reachable (Rails' answer) and not
jroot, = oidc_root("Oidc Jit Root", "oidc-c", "sek", token_endpoint_auth_method: "client_secret_basic", jit_provisioning: true)
droot, = oidc_root("Oidc Jit Dead Root", "oidc-c", "sek", token_endpoint_auth_method: "client_secret_basic", jit_provisioning: true,
                   token_host: "http://no-such-idp.invalid:8080")
ids.merge!(jroot: jroot.id, droot: droot.id)
ids.merge!(oroot: oroot.id, oaac: oaac.id, proot: proot.id, paac: paac.id, uroot: uroot.id, uaac: uaac.id)
# w24 auth-routes round 2: CAS against the fake server at w25-idp-4
# (rust/scripts/w24-auth-routes/idp.py, /cas/proxyValidate). The ticket names
# the scenario.
croot = Account.create!(name: "Cas Root")
croot.authentication_providers.create!(auth_type: "canvas")
caac = croot.authentication_providers.create!(auth_type: "cas", auth_base: "http://w25-idp-4:8080/cas")
other_cas = croot.authentication_providers.create!(auth_type: "cas", auth_base: "http://w25-idp-4:8080/cas")
cas_user = User.create!(name: "Cas User", workflow_state: "registered")
cas_user.pseudonyms.create!(account: croot, unique_id: "cas.user", authentication_provider: caac)
# no provider: found through `[nil, self]`, then attached to this one
plain = User.create!(name: "Cas Plain", workflow_state: "pre_registered")
plain.pseudonyms.create!(account: croot, unique_id: "cas.plain", password: "password123", password_confirmation: "password123")
other = User.create!(name: "Cas Other", workflow_state: "registered")
other.pseudonyms.create!(account: croot, unique_id: "cas.other", authentication_provider: other_cas)
gone = User.create!(name: "Cas Gone", workflow_state: "registered")
gone.pseudonyms.create!(account: croot, unique_id: "cas.gone", authentication_provider: caac)
gone.update_columns(workflow_state: "deleted")
ids.merge!(croot: croot.id, caac: caac.id, other_cas: other_cas.id)
# a CAS server that refuses connections
cdroot = Account.create!(name: "Cas Down Root")
cdroot.authentication_providers.create!(auth_type: "canvas")
cdroot.authentication_providers.create!(auth_type: "cas", auth_base: "http://w25-idp-4:9/cas")
ids.merge!(cdroot: cdroot.id)
# wave 25: OIDC edge roots
def odd_root(key, name, ids, **attrs)
  a, aac = oidc_root(name, "oidc-c", "sek", token_endpoint_auth_method: "client_secret_basic")
  attrs.each { |k, v| aac.send("#{k}=", v) }
  aac.save!(validate: false)
  oidc_user(a, aac, "oidc.user")
  ids[key] = a.id
  ids["#{key}_gid"] = aac.global_id.to_s
  aac
end
odd_root(:ncroot, "Oidc No Client", ids, client_id: nil)
odd_root(:qroot, "Oidc Query Url", ids, authorize_url: "#{IDP}/authorize?prompt=login&b=2+3")
odd_root(:p80root, "Oidc Port 80", ids, authorize_url: "http://w25-idp-4:80/authorize")
odd_root(:relroot, "Oidc Relative", ids, authorize_url: "/authorize/../x")
odd_root(:badroot, "Oidc Bad Url", ids, authorize_url: "#{IDP}/auth orize")
odd_root(:amroot, "Oidc Auth Method", ids, token_endpoint_auth_method: "client_secret_jwt")
odd_root(:rtroot, "Oidc Retries", ids).tap { |a| a.settings["oauth2_timeout_retries"] = 2; a.save! }
to = odd_root(:toroot, "Oidc Cutoff", ids)
Setting.set("service_oauth:#{to.global_id}_cutoff", "0")
odd_root(:dbroot, "Oidc Debugging", ids)
JWKS = <<~'JSON'.strip
  {"keys": [{"kty": "RSA", "kid": "k1", "n": "ixA1yyNZjW6obVW8C-1PZCvdxzfjFfNn_kieyGQN_oMmlWzqDgRz2bswhaE5KXiiMsNXUR_3y350qnFrmbSz5FxRAMfIWOT9d4KGLuaBkKthvAgg8k7-4v-bjD77F0EYf_a84pQovqsVSw35IKmg4JvREnsoXPxhFh0TBYuuTxYs5UPeKvKLzAKQJ9Ts98h-hvLVcqswAz4soc7yyqEptPasnbY1J0GRNLj47yUwk1Os4Gy75vLNuuABvWksZiYH1ieHT021XHAkS8yUMEXrEjd_N0oOaqW7MACW9ifQueXRPwTk3RCWjpA0IPUOzlGMGrxyGlkZUZ0yJ4HFkYznCw", "e": "AQAB"}, {"kty": "EC", "kid": "e1", "crv": "P-256", "x": "Y1nl_q0OxiNhb0OJTOjkYheChxRupxpRcyvURPZq2uI", "y": "wCncj3N6MEPWaXTUMWvhTnvdTEUyTTZ1cFtfR5vQx7Y"}]}
JSON
odd_root(:jwroot, "Oidc Jwks", ids, jwks: JWKS)
odd_root(:juroot, "Oidc Jwks Uri", ids, jwks: JWKS, jwks_uri: "#{IDP}/jwks")
ids[:o_state] = Canvas::Security.create_jwt({ aac_id: oaac.global_id, nonce: "abc", host: "www.example.com" }, 1.year.from_now)
# wave 25: JIT provisioning and federated attributes
FED = { "email" => { "attribute" => "email" }, "display_name" => "name",
        "given_name" => { "attribute" => "given_name", "provisioning_only" => true },
        "surname" => { "attribute" => "family_name", "provisioning_only" => true },
        "locale" => "locale", "admin_roles" => "roles", "sis_user_id" => "sis", "time_zone" => "tz" }
fedroot, fedaac = oidc_root("Oidc Fed Root", "oidc-c", "sek", token_endpoint_auth_method: "client_secret_basic",
                             jit_provisioning: true, federated_attributes: FED.deep_dup)
fedroot.roles.create!(name: "Fed Admin", base_role_type: "AccountMembership")
oidc_user(fedroot, fedaac, "oidc.user", "Old Name")
taken, = oidc_user(fedroot, fedaac, "oidc.taken")
taken.pseudonyms.first.update!(sis_user_id: "SIS-TAKEN")
ids.merge!(fedroot: fedroot.id)
# federated attributes without JIT
nfroot, nfaac = oidc_root("Oidc Fed NoJit Root", "oidc-c", "sek", token_endpoint_auth_method: "client_secret_basic",
                           federated_attributes: FED.deep_dup)
nfroot.roles.create!(name: "Fed Admin", base_role_type: "AccountMembership")
oidc_user(nfroot, nfaac, "oidc.user", "Old Name")
ids.merge!(nfroot: nfroot.id)
# wave 25: CAS JIT, federation, debugging, cutoff and base URL shapes
def cas_root(name, ids, key, base = "http://w25-idp-4:8080/cas", **attrs)
  a = Account.create!(name:)
  a.authentication_providers.create!(auth_type: "canvas")
  aac = a.authentication_providers.create!(auth_type: "cas", auth_base: base, **attrs)
  ids[key] = a.id
  ids["#{key}_gid"] = aac.global_id.to_s
  [a, aac]
end
cj, cjaac = cas_root("Cas Jit Root", ids, :cjroot, jit_provisioning: true,
                     federated_attributes: { "email" => "email", "display_name" => "displayName", "locale" => "locale" })
User.create!(name: "Cas User", workflow_state: "registered").pseudonyms.create!(account: cj, unique_id: "cas.user", authentication_provider: cjaac)
cf, cfaac = cas_root("Cas Fed Root", ids, :cfroot, federated_attributes: { "display_name" => "displayName" })
User.create!(name: "Cas User", workflow_state: "registered").pseudonyms.create!(account: cf, unique_id: "cas.user", authentication_provider: cfaac)
cas_root("Cas Debug Root", ids, :cdbroot)
_, ctaac = cas_root("Cas Cutoff Root", ids, :ctroot)
Setting.set("service_cas:#{ctaac.global_id}_cutoff", "0")
cas_root("Cas Slash Root", ids, :csroot, "http://w25-idp-4:8080/cas/")
cas_root("Cas Query Root", ids, :cqroot, "http://w25-idp-4:8080/cas?a=1&b")
cas_root("Cas Bad Root", ids, :cbroot, "http://w25-idp-4:8080/c as")
# an `oauth` (OAuth 1) row: no class Rails loads
o1 = Account.create!(name: "OAuth1 Root")
ids[:o1root] = o1.id
ids[:o1aac] = ActiveRecord::Base.connection.select_value(
  "INSERT INTO public.authentication_providers (account_id, auth_type, workflow_state, created_at, updated_at, settings) " \
  "VALUES (#{o1.id}, 'oauth', 'active', now(), now(), '{}') RETURNING id"
)

odd_root(:nestedroot, "Nested query", ids, authorize_url: "#{IDP}/authorize?x%5Bb%5D=1&x%5Ba%5D=2&z%5B%5D=A&z%5B%5D=B")
odd_root(:ecroot, "Extra key types", ids, jwks: { keys: [
  { kid: "p521", kty: "EC", crv: "P-521",
    x: "AMaFjga3BATpzZ4-y2YjlbRCnGSBOQU_tSH4KK9ga009uqFLXnfv51ko_h3BJ6L_qN4zSLPBhWpCm_l-fjHC5b1m",
    y: "ARg5KWp4mjvABFyKX7QsfRvZmPVESVebRGgXr70XJz5mLJfucple9CZAxVC5AT-tB2E1PHCGonLCQIi-lHaf0WZQ" },
  { kid: "ed", kty: "OKP", crv: "Ed25519", x: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA" }
] }.to_json)
