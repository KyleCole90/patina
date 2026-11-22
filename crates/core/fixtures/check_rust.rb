# frozen_string_literal: true

# Has the real encrypted_cookie_store and MaskingSecrets read what Rust wrote
# to rust_cookies.json (refresh it with UPDATE_RUST_FIXTURES=1 cargo test).
# Run from the repo root:
#
#   docker compose run --rm -T --no-deps web \
#     bundle exec ruby rust/crates/core/fixtures/check_rust.rb

require "json"
require "active_support"
require "encrypted_cookie_store"
require_relative "support"
require_relative "../../../../gems/canvas_breach_mitigation/lib/canvas_breach_mitigation/masking_secrets"

data = JSON.parse(File.read(File.join(__dir__, "rust_cookies.json")))
failures = []
data["cookies"].each do |c|
  session = CookieCodec.new(c["secret"]).decode(c["value"])
  if session.nil?
    failures << "#{c["name"]}: Ruby could not open the cookie"
  elsif describe(session) != c["describe"]
    failures << "#{c["name"]}: Ruby read a different value"
  elsif Marshal.dump(session).unpack1("H*") != c["marshal_hex"]
    failures << "#{c["name"]}: Ruby re-dumps different bytes"
  end
end
data["csrf"].each_with_index do |t, i|
  ok = CanvasBreachMitigation::MaskingSecrets.valid_authenticity_token?({ "_csrf_token" => t["ruby_masked"] }, t["rust_masked"])
  failures << "csrf #{i}: Ruby rejected the Rust-masked token" unless ok
end
puts "cookies=#{data["cookies"].size} csrf=#{data["csrf"].size} failures=#{failures.size}"
puts failures
exit(failures.empty? ? 0 : 1)
