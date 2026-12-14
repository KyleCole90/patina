# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for w25-auth-ldap gate 1 against the OpenLDAP
# fake at w25-ldap-<SLOT> (rust/scripts/w25-auth-ldap/ldap/). Prints one
# JSON line of ids.
require "json"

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
root.authentication_providers.create!(auth_type: "canvas") unless root.authentication_providers.active.where(auth_type: "canvas").exists?

def make_user(root, name, uid: nil, **pseudonym)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: uid || "#{name.downcase.tr(" ", ".")}@example.com",
                           password: "password123", password_confirmation: "password123", **pseudonym)
  u.communication_channels.create!(path: "#{name.downcase.tr(" ", ".")}@example.com", path_type: "email", workflow_state: "active")
  [u, p]
end

sa = Account.site_admin
sa_admin, sa_admin_p = make_user(sa, "Sa Admin")
sa.account_users.create!(user: sa_admin)
_, plain_p = make_user(root, "Plain User")

H = ENV.fetch("LDAP_HOST", "w25-ldap-5")
LIP = ENV.fetch("LDAP_IP", H)
CA = File.read("/tmp/w25ca.crt") rescue nil
SRV = File.read("/tmp/w25srv.crt") rescue nil
admin = { auth_username: "cn=admin,dc=example,dc=com", auth_password: "adminpw" }
good = { auth_host: H, auth_port: 389, auth_over_tls: nil, auth_base: "dc=example,dc=com", auth_filter: "(uid={{login}})" }.merge(admin)
CONFIGS = {
  anon_nil: good.except(:auth_username, :auth_password),
  plain: good,
  badpw: good.merge(auth_password: "nope"),
  nobase: good.merge(auth_base: nil),
  nofilter: good.merge(auth_filter: nil),
  badfilter: good.merge(auth_filter: "(uid={{login}}"),
  badbase: good.merge(auth_base: "dc=nope,dc=com"),
  refused: good.merge(auth_port: 3999),
  nohost: { auth_port: 389, auth_over_tls: nil },
  ldaps: good.merge(auth_port: 636, auth_over_tls: "simple_tls"),
  starttls: good.merge(auth_over_tls: "start_tls"),
  default_tls: good.except(:auth_over_tls),
  verify: good.merge(auth_port: 636, auth_over_tls: "simple_tls", verify_tls_cert_opt_in: true),
  verify_start: good.merge(auth_over_tls: "start_tls", verify_tls_cert_opt_in: true),
  ica: good.merge(auth_port: 636, auth_over_tls: "simple_tls", verify_tls_cert_opt_in: true, internal_ca: CA),
  ica_start: good.merge(auth_over_tls: "start_tls", verify_tls_cert_opt_in: true, internal_ca: CA),
  ica_ip: good.merge(auth_host: LIP, auth_port: 636, auth_over_tls: "simple_tls", verify_tls_cert_opt_in: true, internal_ca: CA),
  leafca: good.merge(auth_port: 636, auth_over_tls: "simple_tls", verify_tls_cert_opt_in: true, internal_ca: SRV),
  junkca: good.merge(auth_port: 636, auth_over_tls: "simple_tls", verify_tls_cert_opt_in: true, internal_ca: "junk"),
  tls_on_plain: good.merge(auth_over_tls: "simple_tls"),
  tls12: good.merge(auth_port: 636, auth_over_tls: "simple_tls", requested_authn_context: "TLSv1_2"),
  tls_bogus: good.merge(auth_port: 636, auth_over_tls: "simple_tls", requested_authn_context: "bogus"),
  tls_weird: good.merge(auth_over_tls: "weird"),
  substr: good.merge(auth_filter: "(&(objectClass=inetOrgPerson)(|(uid={{login}})(mail={{login}}*)))"),
  bare: good.merge(auth_filter: "uid={{login}}"),
}.freeze
ids = { root: root.id, sa_admin_p: sa_admin_p.id, plain_p: plain_p.id }
CONFIGS.each do |name, cfg|
  a = Account.create!(name: "ldap #{name}")
  a.authentication_providers.create!(auth_type: "canvas")
  ap = a.authentication_providers.new({ auth_type: "ldap" }.merge(cfg))
  ap.save!(validate: false)
  ids[name] = a.id
  ids["#{name}_ap"] = ap.id
end
two = Account.create!(name: "ldap two")
[CONFIGS[:plain], CONFIGS[:badpw]].each { |cfg| two.authentication_providers.new({ auth_type: "ldap" }.merge(cfg)).save!(validate: false) }
ids[:two] = two.id
none = Account.create!(name: "ldap none")
none.authentication_providers.create!(auth_type: "canvas")
ids[:none] = none.id
Setting.set("test_ldap_connection_timeout", "5")
# LDAP logins: a root with canvas and LDAP providers per scenario
def ldap_root(ids, key, cfg, **acct)
  a = Account.create!(name: "login #{key}", **acct)
  a.authentication_providers.create!(auth_type: "canvas")
  ap = a.authentication_providers.new({ auth_type: "ldap" }.merge(cfg))
  ap.save!(validate: false)
  ids[key] = a.id
  ids["#{key}_ap"] = ap.id
  [a, ap]
end

def login_user(a, name, uid, ap: nil)
  u = User.create!(name:, workflow_state: "registered")
  u.pseudonyms.create!(account: a, unique_id: uid, password: "password123", password_confirmation: "password123",
                       authentication_provider: ap)
  u
end
lg, lg_ap = ldap_root(ids, :lg, good)
login_user(lg, "Ldap One", "ldapuser1", ap: lg_ap)
login_user(lg, "Ldap Two", "ldapuser2")
login_user(lg, "Canvas Only", "canvasonly")
login_user(lg, "No Mail", "nomail", ap: lg_ap)
lg_mail, = ldap_root(ids, :lg_mail, good.merge(identifier_format: "mail"))
login_user(lg_mail, "Mail One", "ldapuser1@example.com")
lg_ref, = ldap_root(ids, :lg_refused, good.merge(auth_port: 3999))
login_user(lg_ref, "Refused User", "refuser")
lg_slow, = ldap_root(ids, :lg_slow, good.merge(auth_port: 3899))
login_user(lg_slow, "Slow User", "slowuser")
lg_persist, = ldap_root(ids, :lg_persist, good)
login_user(lg_persist, "Persist Two", "ldapuser2")
lg_persist.enable_feature!(:persist_inferred_authentication_providers)
# JIT provisioning: no Canvas logins, so a directory bind creates one
ldap_root(ids, :lg_jit, good.merge(jit_provisioning: true))
ldap_root(ids, :lg_jit_mail, good.merge(jit_provisioning: true, identifier_format: "mail"))
Setting.set("ldap_timelimit", "1")
# SNS push channels: a token per developer key ARN
push_user, push_p = make_user(root, "Push User")
push_user.communication_channels.create!(path: "push", path_type: "push", workflow_state: "active")
ids[:push_p] = push_p.id
{ sns: "arn:aws:sns:us-east-1:123456789012:app/GCM/app", sns_badarn: "notanarn",
  sns_noregion: "arn:aws:sns::123456789012:app/GCM/app", sns_none: nil }.each do |key, arn|
  dk = DeveloperKey.create!(name: key.to_s, sns_arn: arn, account: root, workflow_state: "active", is_lti_key: false)
  dk.developer_key_account_bindings.update_all(workflow_state: "on")
  at = AccessToken.create!(user: push_user, developer_key: dk, purpose: key.to_s)
  ids["#{key}_token"] = at.full_token
  ids["#{key}_at"] = at.id
end
sns_at = AccessToken.find(ids["sns_at"])
gid = sns_at.global_id
now = Time.now.utc
{ "own" => "own-#{gid}", "theirs" => "theirs", "missing" => "missing", "err" => "err" }.each do |tok, tail|
  NotificationEndpoint.insert({ access_token_id: sns_at.id, token: "del-#{tok}", arn: "arn:aws:sns:us-east-1:123456789012:endpoint/GCM/app/#{tail}",
                                workflow_state: "active", created_at: now, updated_at: now })
end
NotificationEndpoint.insert({ access_token_id: sns_at.id, token: "exists-1", arn: "arn:aws:sns:us-east-1:123456789012:endpoint/GCM/app/exists-1",
                              workflow_state: "active", created_at: now, updated_at: now })
# reCAPTCHA: a self-registration root with CAPTCHA on, one without
cap = Account.create!(name: "captcha")
(cap.canvas_authentication_provider || cap.authentication_providers.create!(auth_type: "canvas"))
  .update!(self_registration: "all", enable_captcha: true)
cap.settings[:self_enrollment] = "any"
cap.save!
cap_sam, = make_user(cap, "Cap Sam")
course = cap.courses.create!(name: "Cap Course", workflow_state: "available")
course.update_columns(self_enrollment_code: "capcode", self_enrollment: true)
ids[:cap] = cap.id
ids[:cap_code] = cap_sam.generate_observer_pairing_code.code
nocap = Account.create!(name: "no captcha")
(nocap.canvas_authentication_provider || nocap.authentication_providers.create!(auth_type: "canvas"))
  .update!(self_registration: "all")
ids[:nocap] = nocap.id
# EXTRA_SEED
puts ids.to_json
