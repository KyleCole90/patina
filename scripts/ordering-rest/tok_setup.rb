# frozen_string_literal: true
# Gate 1 fixtures: profile#settings for a user with several access tokens
# whose heap order differs from id order (one updated after the others).
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
mk = lambda do |name, key|
  u = User.create!(name:)
  u.register!
  u.pseudonyms.create!(unique_id: "tok_#{key}_#{tag}@example.com", account: Account.default)
  u.communication_channels.create!(path: "tok_#{key}_#{tag}@example.com").confirm!
  u
end
u = mk.call("TOK User", "u")
t1 = u.access_tokens.create!(purpose: "first")
u.access_tokens.create!(purpose: "second", permanent_expires_at: 3.days.from_now)
u.access_tokens.create!(purpose: "third")
t1.update!(purpose: "first renamed")
one = mk.call("TOK One", "o")
one.access_tokens.create!(purpose: "only")
none = mk.call("TOK None", "n")
cases = [
  ["several", "GET", "/profile/settings", u.pseudonym.id, nil],
  ["one", "GET", "/profile/settings", one.pseudonym.id, nil],
  ["none", "GET", "/profile/settings", none.pseudonym.id, nil],
  ["anonymous", "GET", "/profile/settings", nil, nil],
]
puts "FIXTURES=" + JSON.generate(cases:, accept: "text/html", warm: true)
