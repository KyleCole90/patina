require "json/jwt"
require "active_support/all"

# The test harness installs this fixture key when the RCS header is set.
KEY = "astringthatisactually32byteslong"
def encrypted(data, alg = "dir", enc = "A256GCM")
  jwe = JSON::JWE.new(data)
  jwe.alg = alg
  jwe.enc = enc
  jwe.encrypt!(KEY)
  jwe.to_s
end

def segment(data)
  Base64.urlsafe_encode64(data.to_json, padding: false)
end
tokens = {}
[{}, { iat: "yesterday" }, { iat: true }, { nbf: [0] }, { nbf: {bad: true} }].each do |claims|
  signed = JSON::JWT.new.merge!(claims).sign(KEY, :HS256)
  tokens[claims.inspect] = encrypted(signed)
end
rsa = OpenSSL::PKey::RSA.generate(2048)
tokens["unknown RSA key"] = encrypted(JSON::JWT.new(sub: 1).sign(rsa, :RS256))
tokens["plain RSA"] = JSON::JWT.new(sub: 1).sign(rsa, :RS256).to_s
tokens["nested"] = encrypted(tokens["{}"])
tokens["non-object"] = encrypted([segment(alg: "HS256"), segment([]), "QQ"].join("."))
tokens["outer array"] = [segment([]), segment({}), "QQ"].join(".")
tokens["number alg"] = [segment(alg: 1), segment({}), "QQ"].join(".")
%w[A128GCM A128CBC-HS256 A256CBC-HS512].each do |enc|
  tokens[enc] = [segment(alg: "dir", enc:), "", "aWlpaWlpaWlpaWlp", "eA", "eHh4eHh4eHh4eHh4eHh4eA"].join(".")
end
%w[RSA1_5 RSA-OAEP A128KW A256KW].each do |alg|
  tokens[alg] = [segment(alg:, enc: "A256GCM"), "", "aWlpaWlpaWlpaWlp", "eA", "eHh4eHh4eHh4eHh4eHh4eA"].join(".")
end
signed = JSON::JWT.new(sub: 1).sign(KEY, :HS256)
tokens["wrapped gcm"] = encrypted(signed, "A256KW", "A128GCM")
tokens["wrapped cbc"] = encrypted(signed, "A256KW", "A256CBC-HS512")
tokens["direct cbc"] = encrypted(signed, "dir", "A128CBC-HS256")
puts JSON.generate(tokens.transform_values { |raw| Base64.strict_encode64(raw) })
