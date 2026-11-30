# frozen_string_literal: true
# Fixture: a user with a password, for a real session cookie (wave 14).
require "json"
u = User.create!(name: "FSV14 User")
p = u.pseudonyms.create!(unique_id: "fsv14_#{SecureRandom.hex(4)}@example.com", account: Account.default, password: "asdfasdf123", password_confirmation: "asdfasdf123")
u.register!
puts({ user: u.id, login: p.unique_id, password: "asdfasdf123" }.to_json)
