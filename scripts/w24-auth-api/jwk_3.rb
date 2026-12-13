rsa = CanvasSecurity::RSAKeyPair.new.to_jwk
ec = JSON::JWK.new(OpenSSL::PKey::EC.generate("prime256v1"))
b64 = ->(bytes) { Base64.urlsafe_encode64(bytes, padding: false) }
put = lambda do |prefix, name, value|
  Setting.set("dynamic_settings:store/canvas/#{prefix}/#{name}", value.is_a?(String) ? value : value.to_json)
end
put.("lti-keys", "jwk-present.json", ec.merge(crv: "P-999"))
put.("services-jwt", "jwk-present.json", ec.merge(x: ec[:y]))
put.("oauth2-asymmetric", "jwk-present.json", ec.merge(x: b64.("\x01" * 31)))
Setting.set("public_jwk_cache_age_in_seconds", "1,no-store")
