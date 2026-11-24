# frozen_string_literal: true

# Bidirectional signed-message differential between Rails and Rust:
# 1. Rust-signed LTI 1.1 OAuth 1.0a POST launch params -> Rails verifies via IMS::LTI::Services::MessageAuthenticator
# 2. Rails-signed LTI 2 client_assertion JWT -> Rust POST /api/lti/accounts/:id/authorize -> Rails verifies Rust-minted JWT
# 3. Rails-minted LTI 2 AccessToken JWT -> Rust verifies on GET /api/lti/tool_proxy/:guid (and rejects tampered)
# 4. Rails-signed OAuth 1.0a + oauth_body_hash + AnalyticsService/LogoutService tokens -> Rust verifies (and rejects tampered/replay)
#
# Usage: rails runner rust/scripts/lti/crypto_diff.rb RUST_URL SETUP_JSON RUST_SIGNED_OAUTH_JSON
require "json"
require "net/http"
require "uri"
require "oauth"

rust_url = ARGV[0]
setup = JSON.parse(File.read(ARGV[1]))
rust_signed_path = ARGV[2]
rails_url = ARGV[3]

redis_db = Integer(ENV.fetch("PARALLEL_INDEX", "1"))
redis_cache = ActiveSupport::Cache::RedisCacheStore.new(url: "redis://redis:6379/#{redis_db}")

failures = []
passed = 0

def check(name, cond, detail = nil)
  if cond
    puts "PASS: #{name}"
    true
  else
    puts "FAIL: #{name}#{detail ? " (#{detail})" : ""}"
    false
  end
end

# --- 1. Rust-signed LTI 1.1 OAuth 1.0a POST launch -> Rails verifies ---
if rust_signed_path && File.exist?(rust_signed_path)
  vectors = JSON.parse(File.read(rust_signed_path))
  vectors.each do |vec|
    url = vec["url"]
    secret = vec["secret"]
    params = vec["params"]
    auth = IMS::LTI::Services::MessageAuthenticator.new(url, params, secret)
    ok = auth.valid_signature?
    passed += 1 if check("Rust->Rails OAuth1 POST launch (#{vec['name']})", ok, "sig=#{params['oauth_signature']}")
    failures << vec["name"] unless ok

    bad_auth = IMS::LTI::Services::MessageAuthenticator.new(url, params, "#{secret}_wrong")
    ok_bad = !bad_auth.valid_signature?
    passed += 1 if check("Rust->Rails OAuth1 rejects wrong secret (#{vec['name']})", ok_bad)
    failures << "#{vec['name']}_wrong_secret" unless ok_bad
  end
end

# --- 2. Rails-signed client_assertion -> Rust mints LTI 2 AccessToken JWT -> Rails verifies ---
root_id = setup["root_id"]
tp_guid = setup["tool_proxy_guid"]
tp_secret = setup["tool_proxy_secret"]
auth_uri = URI("#{rust_url}/api/lti/accounts/#{root_id}/authorize")
jti1 = SecureRandom.uuid
iat1 = Time.now.to_i
assertion = JSON::JWT.new(
  sub: tp_guid,
  iss: "https://tool2.example.com",
  aud: "http://www.example.com/api/lti/accounts/#{root_id}/authorize",
  iat: iat1,
  exp: iat1 + 300,
  jti: jti1
).sign(tp_secret, :HS256).to_s

req = Net::HTTP::Post.new(auth_uri)
req["Host"] = "www.example.com"
req["X-Canvas-Test-Reset"] = "1"
req.set_form_data(
  "grant_type" => "urn:ietf:params:oauth:grant-type:jwt-bearer",
  "assertion" => assertion
)
res = Net::HTTP.start(auth_uri.hostname, auth_uri.port) { |http| http.request(req) }
if check("Rails assertion -> Rust /authorize returns 200", res.code.to_i == 200, "code=#{res.code} body=#{res.body}")
  passed += 1
  body = JSON.parse(res.body)
  rust_jwt = body["access_token"]
  decoded = Canvas::Security.decode_jwt(rust_jwt)
  tok = Lti::OAuth2::AccessToken.from_jwt(
    aud: "www.example.com",
    jwt: rust_jwt
  )
  valid = begin
    tok.validate!
    true
  rescue => e
    e.message
  end
  ok_jwt = valid == true && decoded[:sub] == tp_guid && decoded[:reg_key] == tp_guid
  passed += 1 if check("Rust->Rails Lti::OAuth2::AccessToken.validate!", ok_jwt, "valid=#{valid} sub=#{decoded[:sub]}")
  failures << "rust_jwt_validate" unless ok_jwt
else
  failures << "rust_authorize"
end

# --- 2b. Replaying exact same client_assertion (same jti) must be refused on both Rust & Rails ---
res_replay = Net::HTTP.start(auth_uri.hostname, auth_uri.port) { |http| http.request(req) }
ok_jti_replay = res_replay.code.to_i == 400 && JSON.parse(res_replay.body)["error"] == "invalid_grant"
passed += 1 if check("Rust /authorize rejects replayed client_assertion jti (400)", ok_jti_replay, "code=#{res_replay.code} body=#{res_replay.body}")
failures << "rust_jti_replay" unless ok_jti_replay

# --- 2c. Shared Redis nonce store: Rails RedisCacheStore sees Rust's stored jti ---
nonce_key1 = "nonce:#{tp_guid}:#{jti1}"
ok_r2rails_nonce = redis_cache.exist?(nonce_key1) && redis_cache.read(nonce_key1) == "OK"
passed += 1 if check("Rust->Rails shared Redis nonce key readable by RedisCacheStore", ok_r2rails_nonce, "exist=#{redis_cache.exist?(nonce_key1)} val=#{redis_cache.read(nonce_key1).inspect}")
failures << "rust_to_rails_nonce" unless ok_r2rails_nonce

# --- 2d. Shared Redis nonce store: Rust rejects jti written by Rails RedisCacheStore ---
jti2 = SecureRandom.uuid
iat2 = Time.now.to_i
redis_cache.write("nonce:#{tp_guid}:#{jti2}", "OK", expires_in: 300)
assertion2 = JSON::JWT.new(
  sub: tp_guid,
  iss: "https://tool2.example.com",
  aud: "http://www.example.com/api/lti/accounts/#{root_id}/authorize",
  iat: iat2,
  exp: iat2 + 300,
  jti: jti2
).sign(tp_secret, :HS256).to_s
req2 = Net::HTTP::Post.new(auth_uri)
req2["Host"] = "www.example.com"
req2["X-Canvas-Test-Reset"] = "1"
req2.set_form_data(
  "grant_type" => "urn:ietf:params:oauth:grant-type:jwt-bearer",
  "assertion" => assertion2
)
res2 = Net::HTTP.start(auth_uri.hostname, auth_uri.port) { |http| http.request(req2) }
ok_rails2rust_nonce = res2.code.to_i == 400 && JSON.parse(res2.body)["error"] == "invalid_grant"
passed += 1 if check("Rails->Rust shared Redis nonce rejected by Rust /authorize (400)", ok_rails2rust_nonce, "code=#{res2.code} body=#{res2.body}")
failures << "rails_to_rust_nonce" unless ok_rails2rust_nonce

# --- 3. Rails-minted LTI 2 AccessToken JWT -> Rust verifies & rejects tampered ---
rails_jwt = Lti::OAuth2::AccessToken.create_jwt(
  sub: tp_guid,
  aud: "www.example.com",
  reg_key: tp_guid
).to_s
stud_id = setup["student_id"]
user_uri = URI("#{rust_url}/api/lti/users/#{stud_id}")
req = Net::HTTP::Get.new(user_uri)
req["Host"] = "www.example.com"
req["X-Canvas-Test-Reset"] = "1"
req["Authorization"] = "Bearer #{rails_jwt}"
res = Net::HTTP.start(user_uri.hostname, user_uri.port) { |http| http.request(req) }
ok_r2r = res.code.to_i == 200
passed += 1 if check("Rails->Rust LTI2 Bearer JWT accepted on users_api#show", ok_r2r, "code=#{res.code}")
failures << "rails_jwt_to_rust" unless ok_r2r

# Tamper last char of signature
tampered_jwt = rails_jwt[0..-2] + (rails_jwt[-1] == "A" ? "B" : "A")
req["Authorization"] = "Bearer #{tampered_jwt}"
res_bad = Net::HTTP.start(user_uri.hostname, user_uri.port) { |http| http.request(req) }
ok_tamper = res_bad.code.to_i == 401
passed += 1 if check("Rails->Rust tampered LTI2 Bearer JWT rejected (401)", ok_tamper, "code=#{res_bad.code}")
failures << "rails_jwt_tamper" unless ok_tamper

# --- 4. Rails-signed OAuth 1.0a + oauth_body_hash + AnalyticsService token -> Rust verifies ---
course_tool_key = setup["course_tool_key"]
course_tool_secret = setup["course_tool_secret"]
analytics_tok = setup["analytics_token"]
xapi_path = "/api/lti/v1/xapi/#{analytics_tok}"
xapi_body = JSON.generate({ "result" => { "duration" => "PT15S" } })
consumer = OAuth::Consumer.new(course_tool_key, course_tool_secret, site: "http://www.example.com")
signed_req = consumer.create_signed_request(
  :post,
  xapi_path,
  nil,
  { body_hash: Base64.strict_encode64(Digest::SHA1.digest(xapi_body)) },
  xapi_body,
  { "Content-Type" => "application/json" }
)
# Send signed Authorization header to Rust
xapi_uri = URI("#{rust_url}#{xapi_path}")
req = Net::HTTP::Post.new(xapi_uri)
req["Host"] = "www.example.com"
req["X-Canvas-Test-Reset"] = "1"
req["Content-Type"] = "application/json"
req["Authorization"] = signed_req["Authorization"]
req.body = xapi_body
res_xapi = Net::HTTP.start(xapi_uri.hostname, xapi_uri.port) { |http| http.request(req) }
ok_xapi = res_xapi.code.to_i == 200
passed += 1 if check("Rails->Rust OAuth1 + oauth_body_hash + AnalyticsToken accepted", ok_xapi, "code=#{res_xapi.code} body=#{res_xapi.body}")
failures << "rails_oauth1_xapi" unless ok_xapi

# Tampered OAuth signature must fail (401)
bad_sig_auth = signed_req["Authorization"].sub(/oauth_signature="[^"]+"/, 'oauth_signature="AAAAAAAAAAAAAAAAAAAAAAAAAAA%3D"')
req["Authorization"] = bad_sig_auth
res_xapi_bad = Net::HTTP.start(xapi_uri.hostname, xapi_uri.port) { |http| http.request(req) }
ok_xapi_bad = res_xapi_bad.code.to_i == 401
passed += 1 if check("Rails->Rust tampered OAuth1 signature rejected (401)", ok_xapi_bad, "code=#{res_xapi_bad.code}")
failures << "rails_oauth1_xapi_tamper" unless ok_xapi_bad

# Replaying exact same nonce must fail (401)
req["Authorization"] = signed_req["Authorization"]
req.body = xapi_body
res_xapi_replay = Net::HTTP.start(xapi_uri.hostname, xapi_uri.port) { |http| http.request(req) }
ok_replay = res_xapi_replay.code.to_i == 401
passed += 1 if check("Rails->Rust OAuth1 nonce replay rejected (401)", ok_replay, "code=#{res_xapi_replay.code}")
failures << "rails_oauth1_replay" unless ok_replay

# --- 5. Launch role parity (TA, Designer, Student, Teacher in Course; Admin & Non-Admin in Account) ---
if rails_url && !rails_url.empty?
  fetch_launch_payload = lambda do |base_url, path, tok_name, ctx_prefix|
    u = URI("#{base_url}#{path}")
    r = Net::HTTP::Get.new(u)
    r["Host"] = "www.example.com"
    r["X-Canvas-Test-Reset"] = "1"
    r["Authorization"] = "Bearer #{setup['tokens'][tok_name]}"
    resp = Net::HTTP.start(u.hostname, u.port) { |http| http.request(r) }
    return [resp.code.to_i, nil] unless resp.code.to_i == 200

    launch_url = JSON.parse(resp.body)["url"]
    verifier = URI.decode_www_form(URI(launch_url).query.to_s).to_h["verifier"]
    raw_json = redis_cache.redis.with { |rc| rc.get("#{ctx_prefix}:external_tool:sessionless_launch:#{verifier}") }
    [200, raw_json ? JSON.parse(raw_json) : nil]
  end

  role_cases = [
    ["course/teacher", "/api/v1/courses/#{setup['course_id']}/external_tools/sessionless_launch?id=#{setup['course_tool_id']}", "teacher", "Course", "Instructor"],
    ["course/ta", "/api/v1/courses/#{setup['course_id']}/external_tools/sessionless_launch?id=#{setup['course_tool_id']}", "ta", "Course", "urn:lti:role:ims/lis/TeachingAssistant"],
    ["course/designer", "/api/v1/courses/#{setup['course_id']}/external_tools/sessionless_launch?id=#{setup['course_tool_id']}", "designer", "Course", "ContentDeveloper"],
    ["course/student", "/api/v1/courses/#{setup['course_id']}/external_tools/sessionless_launch?id=#{setup['course_tool_id']}", "student", "Course", "Learner"],
    ["account/admin", "/api/v1/accounts/#{root_id}/external_tools/sessionless_launch?id=#{setup['account_tool_id']}", "admin", "Account", "urn:lti:instrole:ims/lis/Administrator"],
    ["account/non_admin", "/api/v1/accounts/#{root_id}/external_tools/sessionless_launch?id=#{setup['account_tool_id']}", "non_admin", "Account", "urn:lti:sysrole:ims/lis/None"],
  ]

  role_cases.each do |label, path, who, ctx_prefix, expected_role|
    rails_code, rails_p = fetch_launch_payload.call(rails_url, path, who, ctx_prefix)
    rust_code, rust_p = fetch_launch_payload.call(rust_url, path, who, ctx_prefix)
    if rails_code != rust_code
      check("Launch roles parity (#{label})", false, "status rails=#{rails_code} rust=#{rust_code}")
      failures << "roles_#{label}"
      next
    end
    if rails_code == 200
      r_roles = rails_p&.dig("tool_settings", "roles")
      u_roles = rust_p&.dig("tool_settings", "roles")
      r_ext = rails_p&.dig("tool_settings", "ext_roles")
      u_ext = rust_p&.dig("tool_settings", "ext_roles")
      ok_roles = (r_roles == u_roles) && (r_ext == u_ext) && (u_roles == expected_role)
      passed += 1 if check("Launch roles parity (#{label})", ok_roles,
                           "roles rails=#{r_roles.inspect} rust=#{u_roles.inspect} ext rails=#{r_ext.inspect} rust=#{u_ext.inspect}")
      failures << "roles_#{label}" unless ok_roles
    else
      passed += 1 if check("Launch roles parity (#{label}: both #{rails_code})", true)
    end
  end
end

puts "\nCRYPTO DIFF SUMMARY: #{passed} passed, #{failures.size} failed"
exit(failures.empty? ? 0 : 1)
