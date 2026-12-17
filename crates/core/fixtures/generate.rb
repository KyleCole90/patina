# frozen_string_literal: true

# Generates the Ruby-side fixtures for canvas-core's marshal, cookie, and
# csrf tests. Run from the repo root:
#
#   docker compose run --rm -T --no-deps web \
#     bundle exec ruby rust/crates/core/fixtures/generate.rb
#
# Writes marshal.json, unsupported.json, cookies.json, and csrf.json next to
# this file. Values are random on every run; commit the output.

require "json"
require "securerandom"
require "base64"
require "rack"
require "rack/mock"
require "active_support"
require "active_support/core_ext/hash/keys"
require "encrypted_cookie_store"
require_relative "support"
require_relative "../../../../gems/canvas_breach_mitigation/lib/canvas_breach_mitigation/masking_secrets"

DIR = __dir__
SECRET = SecureRandom.hex(64)
EXPIRE = 86_400

def hex(bytes) = bytes.unpack1("H*")

def gid(shard, local) = (shard * 10_000_000_000_000) + local

# Values a real Canvas session would hold. Built the way Rails builds them:
# symbol keys stringified by the session object, values from SecureRandom,
# Time.now.utc, global ids, and nested hashes that keep their symbol keys.
def canvas_sessions
  now = Time.now.utc
  big = (2**62) + 10_000_000_000_017
  [
    ["login_session", {
      session_id: SecureRandom.hex(16),
      pseudonym_credentials: SecureRandom.hex(64),
      pseudonym_credentials_id: gid(1, 42),
      user_id: gid(1, 17),
      permissions_key: SecureRandom.uuid,
      used_remember_me_token: true,
      login_aac: gid(1, 1),
    }],
    ["logged_out_session", {
      session_id: SecureRandom.hex(16),
      just_logged_out: now,
      return_to: "https://canvas.example/courses/1/pages/caf%C3%A9?é=ü",
    }],
    ["masquerade_session", {
      session_id: SecureRandom.hex(16),
      pseudonym_credentials: SecureRandom.hex(64),
      pseudonym_credentials_id: big + 1,
      user_id: big,
      become_user_id: (2**62) + 99,
      masquerade_return_to: "/users/#{big}",
      timezone: "America/Denver",
      locale: "fr",
      flash: { "discard" => [], "flashes" => { "notice" => "Bienvenue, Zoë ✓ 日本語 🎉" } },
    }],
    ["oauth_session", {
      session_id: SecureRandom.hex(16),
      user_id: gid(2, 5),
      oauth2: {
        client_id: gid(1, 170),
        redirect_uri: "urn:ietf:wg:oauth:2.0:oob",
        scopes: ["url:GET|/api/v1/courses", "url:GET|/api/v1/users/:id"],
        purpose: nil,
        remember_access: false,
        state: SecureRandom.base64(24),
      },
      oidc_id_token: SecureRandom.base64(300),
      enrollment_uuid: SecureRandom.alphanumeric(40),
      just_logged_out: Time.at(now.to_i, 123_456_789, :nsec).utc,
    }],
    ["empty_session", {}],
  ].map { |name, h| [name, h.stringify_keys] }
end

def shared_values
  s = +"shared ✓"
  big = (2**62) + 5
  t = Time.now.utc
  a = [1, 2]
  h = { "k" => "v" }
  [
    ["link_string", [s, s, "other", s]],
    ["link_bignum", [big, big, (2**62) + 5]],
    ["link_mid_fixnum_takes_index", [2**40, s, 2**40, s]],
    ["link_array", [a, { "a" => a }, a]],
    ["link_hash", { "x" => h, "y" => h }],
    ["link_time", [t, s, t, t.dup]],
  ]
end

def scalars
  ints = [0, 1, -1, 122, 123, -123, -124, 255, 256, -256, -257, 65_535, 65_536,
          (2**24) - 1, 2**24, (2**30) - 1, 2**30, -(2**30), -(2**30) - 1, 2**31,
          2**32, 2**40, (2**62) - 1, 2**62, -(2**62), -(2**62) - 1, (2**63) - 1,
          -(2**63), gid(1, 1), gid(9999, 123_456_789)]
  ints.map { |i| ["int_#{i}", i] } + [["nil", nil], ["true", true], ["false", false]] + floats
end

def floats
  [1.5, 0.0, -0.0, 0.1, 100.0, 120.0, 10.5, 1e100, 1.5e20, 0.001, 0.0001, 1e-5,
   1.0 / 3, -2.5e-7, 2.0**70, 5e-324, Float::MAX, Float::INFINITY,
   -Float::INFINITY, Float::NAN].map { |f| ["float_#{f}", f] } +
    [["float_shared", [1.5, 1.5]]]
end

def strings
  [
    ["str_empty", +""],
    ["str_utf8", "hello"],
    ["str_unicode", "héllo wörld ✓ 日本語 🎉"],
    ["str_us_ascii", SecureRandom.hex(16)],
    ["str_binary", SecureRandom.random_bytes(20)],
    ["str_binary_empty", "".b],
    ["str_300", "x" * 300],
    ["str_70000", "é" * 35_000],
  ]
end

def collections
  [
    ["sym", :foo],
    ["symlinks", [:a, :b, :a, { a: :b }]],
    ["array_empty", []],
    ["array_mixed", [1, "x", :y, nil, true, [false, [2**62]]]],
    ["hash_empty", {}],
    ["hash_default", Hash.new(0).merge("a" => 1)],
    ["hash_default_string", Hash.new("dflt")],
    ["hash_nested", { "a" => { b: { "c" => [1, { d: nil }] } } }],
    ["hash_int_keys", { 1 => "one", (2**62) => "big" }],
  ]
end

def times
  now = Time.now
  [
    ["time_now_utc", now.utc],
    ["time_whole_utc", Time.at(1_763_820_000).utc],
    ["time_nsec_utc", Time.at(1_763_820_000, 123_456_789, :nsec).utc],
    ["time_usec_utc", Time.at(1_763_820_000, 654_321, :usec).utc],
    ["time_offset_plus", Time.at(1_763_820_000, 5, :nsec).getlocal("+05:30")],
    ["time_offset_minus", Time.at(1_763_820_000).getlocal("-07:00")],
    ["time_pre_epoch", Time.utc(1960, 2, 29, 23, 59, 58)],
    ["time_2100", Time.utc(2100, 12, 31, 1, 2, 3)],
  ]
end

marshal = (scalars + strings + collections + times + shared_values + canvas_sessions).map do |name, value|
  { name:, hex: hex(Marshal.dump(value)), value: describe(value) }
end

klass = Object.const_set(:FixtureStruct, Struct.new(:a))
unsupported = [
  ["object", Object.new],
  ["struct", klass.new(1)],
  ["regexp", /x/],
  ["range", 1..2],
  ["class", String],
  ["module", Kernel],
  ["rational", Rational(1, 3)],
  ["string_shift_jis", "abc".encode("Shift_JIS")],
  ["string_extra_ivar", (+"x").tap { |s| s.instance_variable_set(:@a, 1) }],
  ["symbol_unicode", :"é"],
  ["bignum_over_i64", 2**64],
  ["hash_subclass", Class.new(Hash).then { |c| Object.const_set(:HashSub, c) }.new],
  ["array_subclass", Class.new(Array).then { |c| Object.const_set(:ArraySub, c) }.new],
  ["string_subclass", Class.new(String).then { |c| Object.const_set(:StrSub, c) }.new("x")],
  ["time_subclass", Class.new(Time).then { |c| Object.const_set(:TimeSub, c) }.at(0)],
].map { |name, value| { name:, hex: hex(Marshal.dump(value)) } }
truncated = Marshal.dump({ "a" => "bcd" })
unsupported += [
  { name: "truncated", hex: hex(truncated[0...-2]) },
  { name: "trailing_bytes", hex: hex(truncated + "\x00") },
  { name: "bad_version", hex: hex("\x04\x07" + truncated[2..]) },
  { name: "bad_link", hex: hex("\x04\x08[\x06@\x06") },
  { name: "bad_symlink", hex: hex("\x04\x08;\x00") },
]

store = CookieCodec.new(SECRET)

# Cookies from the real store's marshal, plus a few that go through the full
# Rack middleware so the Set-Cookie escaping is the real one too.
cookies = canvas_sessions.map do |name, h|
  value = store.encode(h)
  { name:, secret: SECRET, value:, marshal_hex: hex(Marshal.dump(h)), compressed: value.include?(" ") }
end
cookies << { name: "non_hex_secret", secret: (s = "not-hex-#{"Zq" * 20}"),
             value: CookieCodec.new(s).encode({ "user_id" => 1 }), marshal_hex: hex(Marshal.dump({ "user_id" => 1 })),
             compressed: false }

app = lambda do |env|
  env["rack.session"]["user_id"] = gid(1, 17)
  env["rack.session"][:pseudonym_credentials] = SecureRandom.hex(64)
  env["rack.session"]["flash"] = { "discard" => [], "flashes" => { "notice" => "Salut Zoë" } }
  [200, {}, ["ok"]]
end
mw = ActionDispatch::Cookies.new(ActionDispatch::Session::EncryptedCookieStore.new(app, secret: SECRET, key: "_normandy_session", expire_after: EXPIRE))
2.times do |i|
  env = Rack::MockRequest.env_for("http://canvas.test/")
  _, headers, = mw.call(env)
  header = Array(headers["set-cookie"]).join("\n")
  escaped = header[/\A_normandy_session=([^;]*)/, 1]
  value = Rack::Utils.unescape(escaped)
  session = store.decode(value)
  raise "middleware cookie did not round trip" unless session
  cookies << { name: "middleware_#{i}", secret: SECRET, value:, escaped:,
               marshal_hex: hex(Marshal.dump(session)), compressed: value.include?(" ") }
end

csrf = Array.new(4) do
  ms = CanvasBreachMitigation::MaskingSecrets
  jar = {}
  first = ms.masked_authenticity_token(jar)
  raw = ms.send(:unmasked_token, first)
  masked = [first] + Array.new(3) { ms.masked_token(raw) }
  # Ruby ignores decoded bytes past 64, so this still unmasks to raw.
  long = Base64.strict_encode64(Base64.strict_decode64(first) + "zz")
  raise "long token" unless ms.valid_authenticity_token?({ "_csrf_token" => first }, long)
  { raw_hex: hex(raw), masked:, long: }
end
csrf_invalid = ["", "not base64!", Base64.strict_encode64("x" * 63), Base64.strict_encode64("x" * 32),
                Base64.encode64("x" * 64)]

File.write(File.join(DIR, "marshal.json"), JSON.pretty_generate(marshal) + "\n")
File.write(File.join(DIR, "unsupported.json"), JSON.pretty_generate(unsupported) + "\n")
File.write(File.join(DIR, "cookies.json"), JSON.pretty_generate(cookies) + "\n")
File.write(File.join(DIR, "csrf.json"), JSON.pretty_generate({ tokens: csrf, invalid: csrf_invalid }) + "\n")
puts "marshal=#{marshal.size} unsupported=#{unsupported.size} cookies=#{cookies.size} csrf=#{csrf.size}"
