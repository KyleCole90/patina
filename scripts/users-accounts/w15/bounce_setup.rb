# frozen_string_literal: true
# profile#settings dismisses the bouncing channel message.
require_relative "_reset"
root = Account.default
u = User.create!(name: "Bouncy", workflow_state: "registered")
p = u.pseudonyms.create!(account: root, unique_id: "bouncy@example.com", password: "asdfasdf", password_confirmation: "asdfasdf")
cc = u.communication_channels.create!(path: "bouncy@example.com", path_type: "email") { |c| c.workflow_state = "active" }
cc.update_columns(bounce_count: 6, last_bounce_at: Time.now.utc)
u.show_bouncing_channel_message!
v = User.create!(name: "Plain", workflow_state: "registered")
vp = v.pseudonyms.create!(account: root, unique_id: "plain@example.com", password: "asdfasdf", password_confirmation: "asdfasdf")
puts({ who: p.id, plain: vp.id }.to_json)
