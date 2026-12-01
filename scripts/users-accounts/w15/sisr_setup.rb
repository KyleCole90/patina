# frozen_string_literal: true
# users#create enable_sis_reactivation (users_api_spec "sis reactivation").
require_relative "_reset"
require_relative "_changes"
root = Account.default
sa = User.create!(name: "Site Admin", workflow_state: "registered")
sap = sa.pseudonyms.create!(account: root, unique_id: "siteadmin@example.com", password: "asdfasdf", password_confirmation: "asdfasdf")
Account.site_admin.account_users.create!(user: sa)
other = User.create!(name: "Other", workflow_state: "registered")
p = other.pseudonyms.create!(account: root, unique_id: "other@example.com", password: "asdfasdf", password_confirmation: "asdfasdf")
other.communication_channels.create!(path: "other@example.com", path_type: "email") { |c| c.workflow_state = "active" }
p.sis_user_id = "12345"
p.save!
other.remove_from_root_account(root)
active = User.create!(name: "Active", workflow_state: "registered")
active.pseudonyms.create!(account: root, unique_id: "active@example.com", sis_user_id: "777")
nob = User.create!(name: "Nobody", workflow_state: "registered")
nobp = nob.pseudonyms.create!(account: root, unique_id: "nobody@example.com", password: "asdfasdf", password_confirmation: "asdfasdf")
W14Changes.mark
puts({ sa: sap.id, nobody: nobp.id, other: other.id, root: root.id }.to_json)
