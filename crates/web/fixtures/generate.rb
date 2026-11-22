# frozen_string_literal: true

# Generates ctx.json for canvas-web's Ctx tests: session cookies the real
# encrypted_cookie_store wrote, CSRF tokens from MaskingSecrets, and an access
# token with its crypted_token. The Rust test seeds DB rows to match. Run from
# the repo root:
#
#   docker compose run --rm -T --no-deps web \
#     bundle exec ruby rust/crates/web/fixtures/generate.rb
#
# Values are random on every run; commit the output.

require "json"
require "openssl"
require "securerandom"
require "base64"
require "rack"
require "active_support"
require "active_support/core_ext/hash/keys"
require "active_support/core_ext/object/blank"
require "encrypted_cookie_store"
require_relative "../../core/fixtures/support"
require_relative "../../../../gems/canvas_breach_mitigation/lib/canvas_breach_mitigation/masking_secrets"

SECRET = SecureRandom.hex(64)
ENCRYPTION_KEY = SecureRandom.hex(20)
SHARD = 30 # the default shard's switchman_shards.id, as in canvas_test

def gid(local) = (SHARD * 10_000_000_000_000) + local

ids = { user: 101, pseudonym: 201, target_user: 102, target_pseudonym: 202 }
persistence = SecureRandom.hex(64)
login = {
  session_id: SecureRandom.hex(16),
  pseudonym_credentials: persistence,
  # authlogic stores the record's id, Canvas stores the global user id
  pseudonym_credentials_id: ids[:pseudonym],
  user_id: gid(ids[:user]),
}
sessions = {
  login:,
  wrong_persistence_token: login.merge(pseudonym_credentials: SecureRandom.hex(64)),
  # users_controller#masquerade stores params[:user_id], a String
  masquerade_self: login.merge(become_user_id: gid(ids[:user]).to_s),
  masquerade_other: login.merge(become_user_id: gid(ids[:target_user]).to_s),
  anonymous: { session_id: SecureRandom.hex(16) },
  anonymous_become: { session_id: SecureRandom.hex(16), become_user_id: gid(ids[:target_user]).to_s },
  cas: login.merge(cas_session: SecureRandom.hex(8)),
}

store = CookieCodec.new(SECRET)
now = Time.now.to_i
cookies = sessions.transform_values do |h|
  value = store.encode(h.stringify_keys)
  raise "did not round trip" unless store.decode(value) == h.stringify_keys

  # what a client sends back: the value as Rack wrote it in Set-Cookie
  Rack::Utils.escape(value)
end

ms = CanvasBreachMitigation::MaskingSecrets
jar = {}
csrf_cookie = ms.masked_authenticity_token(jar)
raw = ms.send(:unmasked_token, csrf_cookie)

# AccessToken.hashed_token is Canvas::Security.hmac_sha1, which is this call
token = SecureRandom.alphanumeric(64)

File.write(File.join(__dir__, "ctx.json"), JSON.pretty_generate({
  secret: SECRET,
  encryption_key: ENCRYPTION_KEY,
  shard: SHARD,
  cookie_time: now,
  ids:,
  persistence_token: persistence,
  cookies:,
  csrf: {
    cookie: Rack::Utils.escape(csrf_cookie),
    submitted: ms.masked_token(raw),
    other: ms.masked_token(SecureRandom.base64(32)[0, 32]),
  },
  token: { value: token, crypted: OpenSSL::HMAC.hexdigest("sha1", ENCRYPTION_KEY, token) },
}) + "\n")
puts "cookies=#{cookies.size}"
