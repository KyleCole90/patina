key = DeveloperKey.create!(name: "Credentials", account: root, scopes: ["/auth/userinfo"], require_scopes: true)
key.generate_rsa_keypair!(overwrite: true)
key.save!
ids[:client] = key.global_id.to_s
ids[:secret] = key.api_key
other = DeveloperKey.create!(name: "External", account: root, scopes: ["/auth/userinfo"], require_scopes: true)
other.update_column(:client_credentials_audience, "external")
ids[:external] = other.global_id.to_s
ids[:external_secret] = other.api_key
service = DeveloperKey.create!(name: "Service")
service.update_columns(service_user_id: user.id, authorized_flows: ["service_user_client_credentials"])
ids[:service] = service.global_id.to_s
ids[:service_secret] = service.api_key
now = Time.utc(2026, 12, 10, 12).to_i
claims = { iss: "test", sub: ids[:client], aud: "http://www.example.com/login/oauth2/token", iat: now, exp: now + 300, jti: SecureRandom.uuid }
signing_key = JSON::JWK.new(key.private_jwk)
{ valid: claims, bad_aud: claims.merge(aud: "wrong"), expired: claims.merge(exp: now - 1),
  missing: claims.except(:iss, :jti), future: claims.merge(iat: now + 31) }.each do |name, body|
  ids[name] = JSON::JWT.new(body).sign(signing_key, :RS256).to_s
end
ids[:test_signing_key] = Canvas::Security.jwt_encryption_key
%w[client-keys invalid-keys blocked-keys].each do |path|
  remote = DeveloperKey.create!(name: path, account: root, scopes: ["/auth/userinfo"], require_scopes: true)
  host = path == "blocked-keys" ? "w26-idp-9" : "198.18.9.10"
  remote.update_column(:public_jwk_url, "http://#{host}:8080/#{path}")
  ids[path] = claims.merge(sub: remote.global_id.to_s)
end
