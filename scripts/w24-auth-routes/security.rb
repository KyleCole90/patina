# frozen_string_literal: true

{
  fragment: "https://service.example/finish?x=1#end",
  no_query: "https://service.example/finish#end?",
  relative: "/return",
  missing: nil,
  spaces: "https://service.example/bad path",
  unicode: "https://service.example/é",
  empty: ""
}.each do |id, uri|
  ids[id] = Canvas::Security.create_jwt({ redirect_uri: uri }, 1.year.from_now)
end
jwk = CanvasSecurity::RSAKeyPair.new.to_jwk.except(:kid)
Setting.set("dynamic_settings:store/canvas/lti-keys/jwk-present.json", jwk.to_json)
Setting.set("dynamic_settings:store/canvas/oauth2-asymmetric/jwk-present.json", jwk.merge(kid: "2026-12-01_seed").to_json)
Setting.set("dynamic_settings:store/canvas/services-jwt/jwk-present.json", jwk.merge(kid: "bad_key").to_json)
