# frozen_string_literal: true
# Fixture for file_session/clear (wave 14): one user.
require "json"
u = User.create!(name: "FSC14 User")
p = u.pseudonyms.create!(unique_id: "fsc14_#{SecureRandom.hex(4)}@example.com", account: Account.default)
puts({ user_p: p.id }.to_json)
