InstAccessSupport.configure_inst_access!
course.update_columns(workflow_state: "deleted")
ids[:inst_token] = JSON::JWT.new(
  iss: InstAccess::Token::ISSUER, jti: SecureRandom.uuid, iat: NOW.to_i - 60, exp: NOW.to_i + 3600,
  sub: admin.uuid, acct: root.uuid, tenant_auth: { account: root.uuid }
).sign(InstAccess.config.signing_key).to_s
