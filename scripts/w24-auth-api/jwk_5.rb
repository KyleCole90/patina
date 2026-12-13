rsa = CanvasSecurity::RSAKeyPair.new.to_jwk
ec = JSON::JWK.new(OpenSSL::PKey::EC.generate("prime256v1"))
b64 = ->(bytes) { Base64.urlsafe_encode64(bytes, padding: false) }
put = lambda do |prefix, name, value|
  Setting.set("dynamic_settings:store/canvas/#{prefix}/#{name}", value.is_a?(String) ? value : value.to_json)
end
put.("lti-keys", "jwk-present.json", "5")
put.("services-jwt", "jwk-present.json", "false")
put.("oauth2-asymmetric", "jwk-present.json", "null")
Setting.set("public_jwk_cache_age_in_seconds", "max-age=5")
