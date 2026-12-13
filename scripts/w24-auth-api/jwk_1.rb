rsa = CanvasSecurity::RSAKeyPair.new.to_jwk
ec = JSON::JWK.new(OpenSSL::PKey::EC.generate("prime256v1"))
b64 = ->(bytes) { Base64.urlsafe_encode64(bytes, padding: false) }
put = lambda do |prefix, name, value|
  Setting.set("dynamic_settings:store/canvas/#{prefix}/#{name}", value.is_a?(String) ? value : value.to_json)
end
put.("lti-keys", "jwk-present.json", rsa.merge(n: b64.("\x00\x00".b + Base64.urlsafe_decode64(rsa[:n])), kid: "2026-12-01_lead0"))
put.("services-jwt", "jwk-present.json", rsa.except(:e))
put.("oauth2-asymmetric", "jwk-present.json", rsa.except(:kid).merge(alg: "RS256", use: "sig"))
Setting.set("public_jwk_cache_age_in_seconds", "abc")
