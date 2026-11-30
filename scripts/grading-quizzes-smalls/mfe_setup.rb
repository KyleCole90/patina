# Seeds canvas_test_$SLOT: a user who logs in with a password, the override Setting on.
require "json"
root = Account.default
tag = SecureRandom.hex(4)
Setting.set("allow_microfrontend_release_tag_override", "true")
u = User.create!(name: "Mfe User #{tag}")
c = root.courses.create!(name: "MFE #{tag}", workflow_state: "available")
c.enroll_teacher(u, enrollment_state: "active")
hp = u.pseudonyms.create!(unique_id: "mfe-h-#{tag}@example.com", account: root).id
%w[a b].each { |s| u.pseudonyms.create!(unique_id: "mfe-#{s}-#{tag}@example.com", password: "pw-123456789", password_confirmation: "pw-123456789", account: root) }
puts({ root: root.id, a: "mfe-a-#{tag}@example.com", b: "mfe-b-#{tag}@example.com", pw: "pw-123456789", p: hp }.to_json)
