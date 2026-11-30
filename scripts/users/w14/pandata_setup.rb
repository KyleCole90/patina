# frozen_string_literal: true
# users#pandata_events_token with the test config's empty pandata_creds.
require_relative "_reset"
root = Account.default
u = User.create!(name: "Mobile User", workflow_state: "registered")
p = u.pseudonyms.create!(account: root, unique_id: "mobile@example.com")
dk = DeveloperKey.default
other = DeveloperKey.create!(name: "other key")
tok = u.access_tokens.create!(developer_key: dk, purpose: "test")
tok2 = u.access_tokens.create!(developer_key: other, purpose: "test2")
Setting.set("pandata_events_token_allowed_developer_key_ids", dk.global_id.to_s)
puts({ pseudonym: p.id, token: tok.full_token, other_token: tok2.full_token }.to_json)
