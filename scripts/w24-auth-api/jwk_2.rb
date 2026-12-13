rsa = CanvasSecurity::RSAKeyPair.new.to_jwk
ec = JSON::JWK.new(OpenSSL::PKey::EC.generate("prime256v1"))
b64 = ->(bytes) { Base64.urlsafe_encode64(bytes, padding: false) }
put = lambda do |prefix, name, value|
  Setting.set("dynamic_settings:store/canvas/#{prefix}/#{name}", value.is_a?(String) ? value : value.to_json)
end
put.("lti-keys", "jwk-present.json", rsa.merge(n: "!!"))
put.("services-jwt", "jwk-present.json", rsa.merge(e: 65537))
put.("oauth2-asymmetric", "jwk-present.json", ec)
Setting.set("public_jwk_cache_age_in_seconds", "60, public")
