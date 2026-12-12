# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for w22-auth gate 1. Prints one JSON line of ids.
require "json"
require "rotp"

conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!
RequestStore.clear!

root = Account.default(force_create: true)
Account.site_admin(force_create: true)
root.update!(default_time_zone: "UTC")
Account.clear_special_account_cache!(force: true)

def make_user(root, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(
    account: root,
    unique_id: "#{name.downcase.tr(" ", ".")}@example.com",
    password: "password123",
    password_confirmation: "password123"
  )
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

# sso: every delegated provider; canvas stays first so `/login` picks it
sso = Account.create!(name: "SSO Root")
sso.authentication_providers.create!(auth_type: "canvas")
cas = sso.authentication_providers.create!(auth_type: "cas", auth_base: "https://cas.example.com/cas")
oidc = AuthenticationProvider::OpenIDConnect.create!(account: sso, client_id: "oidc-client", client_secret: "s",
                                                      authorize_url: "https://idp.example.com/authorize",
                                                      token_url: "https://idp.example.com/token")
google = AuthenticationProvider::Google.create!(account: sso, client_id: "g-client", client_secret: "s")
microsoft = AuthenticationProvider::Microsoft.create!(account: sso, application_id: "ms-client", application_secret: "s", tenant: "common")
clever = AuthenticationProvider::Clever.create!(account: sso, client_id: "c-client", client_secret: "s")
sso_user, sso_p = make_user(sso, "Sso User")

# flagged: force_login_after_logout on, CAS and OIDC behind canvas
flagged = Account.create!(name: "Flagged Root")
flagged.authentication_providers.create!(auth_type: "canvas")
fcas = flagged.authentication_providers.create!(auth_type: "cas", auth_base: "https://cas.example.com/cas")
foidc = AuthenticationProvider::OpenIDConnect.create!(account: flagged, client_id: "oidc-client", client_secret: "s",
                                                       authorize_url: "https://idp.example.com/authorize",
                                                       token_url: "https://idp.example.com/token")
flagged.enable_feature!(:force_login_after_logout)
fl_user, fl_p = make_user(flagged, "Flag User")

# discovery: an auth_discovery_url
disco = Account.create!(name: "Discovery Root")
disco.authentication_providers.create!(auth_type: "canvas")
doidc = AuthenticationProvider::OpenIDConnect.create!(account: disco, client_id: "oidc-client", client_secret: "s",
                                                       authorize_url: "https://idp.example.com/authorize",
                                                       token_url: "https://idp.example.com/token")
disco.settings[:auth_discovery_url] = "https://discover.example.com/pick?x=1"
disco.save!
disco_user, = make_user(disco, "Disco User")
disco2 = Account.create!(name: "Discovery Root 2")
disco2.authentication_providers.create!(auth_type: "canvas")
AuthenticationProvider::OpenIDConnect.create!(account: disco2, client_id: "oidc-client", client_secret: "s",
                                              authorize_url: "https://idp.example.com/authorize",
                                              token_url: "https://idp.example.com/token")
disco2.settings[:auth_discovery_url] = "https://discover.example.com/pick"
disco2.save!

# wrong account: site admin pseudonyms logging in on the default root
sa = Account.site_admin
sa_plain, sa_plain_p = make_user(sa, "Sa Plain")
sa_admin, sa_admin_p = make_user(sa, "Sa Admin")
sa.account_users.create!(user: sa_admin)

# mfa required for admins
mfa = Account.create!(name: "Mfa Root")
mfa.authentication_providers.create!(auth_type: "canvas")
mfa.settings[:mfa_settings] = :required_for_admins
mfa.save!
mfa_admin, = make_user(mfa, "Mfa Admin")
mfa.account_users.create!(user: mfa_admin)
mfa_plain, = make_user(mfa, "Mfa Plain")

# otp: a user with a secret, and a remember-me cookie for the docker gateway
otp_user, = make_user(root, "Otp User")
otp_user.otp_secret_key = ROTP::Base32.random
otp_user.save!
gw = File.readlines("/proc/net/route").map(&:split).find { |f| f[1] == "00000000" }&.dig(2)
gw_ip = gw && [gw].pack("H*").unpack("C4").reverse.join(".")
otp_cookie = otp_user.otp_secret_key_remember_me_cookie(Time.now.utc, nil, gw_ip)
otp_cookie_other_ip = otp_user.otp_secret_key_remember_me_cookie(Time.now.utc, nil, "10.9.8.7")

root.authentication_providers.create!(auth_type: "canvas") unless root.authentication_providers.active.where(auth_type: "canvas").exists?
user, user_p = make_user(root, "Plain User")

# mob: self-registration and an external password page; mob2: a delegated provider first
mob = Account.create!(name: "Mobile Root")
mob.authentication_providers.create!(auth_type: "canvas", jit_provisioning: true, self_registration: "all")
mob.settings[:change_password_url] = "https://pw.example.com/reset"
mob.save!
mob2 = Account.create!(name: "Mobile Root 2")
mob2.authentication_providers.create!(auth_type: "cas", auth_base: "https://cas.example.com/cas")
mob2.authentication_providers.create!(auth_type: "canvas")
nonce_num_state = Canvas::Security.create_jwt({ aac_id: oidc.global_id, nonce: 5, host: "www.example.com" }, 1.year.from_now)
nonce_blank_state = Canvas::Security.create_jwt({ aac_id: oidc.global_id, nonce: [], host: "www.example.com" }, 1.year.from_now)
# ban: a root that bans a domain, with its own user
ban = Account.create!(name: "Banned Domains Root")
ban.authentication_providers.create!(auth_type: "canvas")
ban.settings[:banned_email_domains] = ["banned.example"]
ban.save!
make_user(ban, "Ban User")
nonce_state = Canvas::Security.create_jwt({ aac_id: oidc.global_id, nonce: "seed-nonce", host: "www.example.com" }, 1.year.from_now)
ids = {
  root: root.id, user_p: user_p.id,
  sso: sso.id, sso_p: sso_p.id, cas: cas.id, oidc: oidc.id, google: google.id, microsoft: microsoft.id, clever: clever.id,
  flagged: flagged.id, fl_p: fl_p.id, fcas: fcas.id, foidc: foidc.id,
  disco: disco.id, doidc: doidc.id, disco2: disco2.id,
  mfa: mfa.id, otp_cookie:, otp_cookie_other_ip:, gw_ip:, sa_admin_p: sa_admin_p.id, nonce_state:, nonce_num_state:, nonce_blank_state:, mob: mob.id, mob2: mob2.id, ban: ban.id,
}
# EXTRA_SEED
puts ids.to_json
