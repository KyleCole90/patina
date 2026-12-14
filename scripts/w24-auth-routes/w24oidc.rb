# w24 auth-routes round 2: OIDC against the fake provider at w24-idp-1
# (rust/scripts/w24-auth-routes/idp.py). One root per client: basic auth,
# post auth with an unknown_user_url, and userinfo by email.
IDP = "http://w24-idp-1:8080"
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
