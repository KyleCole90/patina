# w24 auth-routes round 2: OTP. An optional-MFA root with users whose
# factor is an app, a US SMS number, a foreign SMS number and an email;
# a required-MFA root whose user has no secret yet.
def otp_root(name, mfa)
  a = Account.create!(name:)
  a.authentication_providers.create!(auth_type: "canvas")
  a.settings[:mfa_settings] = mfa
  a.save!
  a
end
otpo = otp_root("Otp Root", :optional)
otpr = otp_root("Otp Required", :required)
OTP_SECRET = "JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP"
def otp_user(root, name, path = nil)
  u, = make_user(root, name)
  u.otp_secret_key = OTP_SECRET
  if path
    cc = path == :email ? u.communication_channels.first : u.communication_channels.create!(path:, path_type: "sms", workflow_state: "active")
    u.otp_communication_channel = cc
  end
  u.save!
  u
end
app = otp_user(otpo, "Otp App")
backup = app.one_time_passwords.create!.code
otp_user(otpo, "Otp Sms", "5551234567")
otp_user(otpo, "Otp Intl", "+445551234567")
otp_user(otpo, "Otp Mail", :email)
cfg, = make_user(otpr, "Otp Cfg")
cfg.communication_channels.create!(path: "5559876543", path_type: "sms", workflow_state: "unconfirmed")
ids.merge!(otpo: otpo.id, otpr: otpr.id, otp_backup: backup)
