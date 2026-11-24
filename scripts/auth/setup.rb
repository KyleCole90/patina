# frozen_string_literal: true
# Seeds an auth test world in the current DB (slot 7) and prints JSON
# with tokens, credentials, and IDs for rust/scripts/auth/http_diff.py.

require "json"

root = Account.default
root.settings[:mfa_settings] = :optional
root.settings[:login_handle_name] = "Campus ID"
root.trusted_referers = "https://trusted.example.com,https://alt.example.com:8443"
root.save!

sub = root.sub_accounts.create!(name: "Auth Sub Account")

site_admin_account = Account.site_admin

def make_user(account, name, email, password, workflow_state: "active", user_state: "registered")
  u = User.create!(name: name, short_name: name, sortable_name: name)
  u.update_column(:workflow_state, user_state) if user_state != u.workflow_state
  p = u.pseudonyms.new(
    unique_id: email,
    account: account,
    password: password,
    password_confirmation: password
  )
  p.save!
  p.update_column(:workflow_state, workflow_state) if workflow_state != p.workflow_state
  cc = u.communication_channels.create!(path: email, path_type: "email", workflow_state: "active")
  tok = u.access_tokens.create!(purpose: "auth_diff_seed", developer_key: DeveloperKey.default)
  [u, p, cc, tok]
end

admin, admin_p, admin_cc, admin_tok = make_user(root, "Auth Admin", "auth_admin@example.com", "AdminPass123!")
root.account_users.create!(user: admin)

site_admin, sa_p, _, sa_tok = make_user(site_admin_account, "Auth SiteAdmin", "auth_siteadmin@example.com", "SiteAdminPass123!")
site_admin_account.account_users.create!(user: site_admin)

student1, s1_p, s1_cc, s1_tok = make_user(root, "Auth Student One", "auth_student1@example.com", "StudentPass123!")
s1_cc2 = student1.communication_channels.create!(path: "student1_alt@example.com", path_type: "email", workflow_state: "unconfirmed")
s1_tok2 = student1.access_tokens.create!(purpose: "extra_token", developer_key: DeveloperKey.default, expires_at: 7.days.from_now)

student2, s2_p, s2_cc, s2_tok = make_user(root, "Auth Student Two", "auth_student2@example.com", "StudentTwo456!")

suspended, susp_p, _, _ = make_user(root, "Auth Suspended", "auth_suspended@example.com", "SuspendedPass123!", workflow_state: "suspended")
deleted_u, del_p, _, _ = make_user(root, "Auth Deleted", "auth_deleted@example.com", "DeletedPass123!", user_state: "deleted")

lockout_u, lock_p, _, _ = make_user(root, "Auth Lockout", "auth_lockout@example.com", "LockoutPass123!")

# OAuth2 DeveloperKeys (one enabled on root account, one disabled to test unauthorized_client)
dev_key = DeveloperKey.create!(
  account: root,
  name: "Auth Diff OAuth Client",
  redirect_uri: "https://client.example.com/callback",
  redirect_uris: ["https://client.example.com/callback", "https://client.example.com/alt"],
  workflow_state: "active"
)
dev_key.account_binding_for(root).update!(workflow_state: "on")

dev_key_off = DeveloperKey.create!(
  account: root,
  name: "Auth Diff Disabled OAuth Client",
  redirect_uri: "https://client.example.com/callback",
  workflow_state: "active"
)
dev_key_off.account_binding_for(root).update!(workflow_state: "off")

# Authentication Providers (keep Canvas primary and no LDAP on root during Canvas login tests;
# LDAP create/show/update/destroy is tested in Section 2d)
ap_canvas = root.authentication_providers.active.find_by(auth_type: "canvas") ||
            root.authentication_providers.create!(auth_type: "canvas")
ap_saml = root.authentication_providers.create!(
  auth_type: "saml",
  idp_entity_id: "http://example.com/saml1",
  log_in_url: "http://example.com/saml1/sli",
  log_out_url: "http://example.com/saml1/slo",
  certificate_fingerprint: "111222",
  identifier_format: "urn:oasis:names:tc:SAML:1.1:nameid-format:emailAddress",
  jit_provisioning: false
)
ap_cas = root.authentication_providers.create!(
  auth_type: "cas",
  auth_base: "127.0.0.1",
  jit_provisioning: false
)

puts JSON.pretty_generate(
  root_account_id: root.id,
  sub_account_id: sub.id,
  site_admin_account_id: site_admin_account.id,
  admin: { id: admin.id, pseudonym_id: admin_p.id, email: admin_p.unique_id, password: "AdminPass123!", token: admin_tok.full_token, token_id: admin_tok.id },
  site_admin: { id: site_admin.id, pseudonym_id: sa_p.id, email: sa_p.unique_id, password: "SiteAdminPass123!", token: sa_tok.full_token },
  student1: {
    id: student1.id, pseudonym_id: s1_p.id, email: s1_p.unique_id, password: "StudentPass123!",
    token: s1_tok.full_token, token_id: s1_tok.id,
    extra_token_id: s1_tok2.id, extra_token: s1_tok2.full_token,
    cc_id: s1_cc.id, cc2_id: s1_cc2.id
  },
  student2: { id: student2.id, pseudonym_id: s2_p.id, email: s2_p.unique_id, password: "StudentTwo456!", token: s2_tok.full_token, token_id: s2_tok.id },
  suspended: { id: suspended.id, pseudonym_id: susp_p.id, email: susp_p.unique_id, password: "SuspendedPass123!" },
  deleted: { id: deleted_u.id, pseudonym_id: del_p.id, email: del_p.unique_id, password: "DeletedPass123!" },
  lockout: { id: lockout_u.id, pseudonym_id: lock_p.id, email: lock_p.unique_id, password: "LockoutPass123!" },
  dev_key: {
    id: dev_key.id,
    global_id: dev_key.global_id.to_s,
    api_key: dev_key.api_key,
    redirect_uri: "https://client.example.com/callback"
  },
  dev_key_off: {
    id: dev_key_off.id,
    global_id: dev_key_off.global_id.to_s,
    api_key: dev_key_off.api_key,
    redirect_uri: "https://client.example.com/callback"
  },
  providers: {
    canvas_id: ap_canvas.id,
    saml_id: ap_saml.id,
    cas_id: ap_cas.id
  }
)
