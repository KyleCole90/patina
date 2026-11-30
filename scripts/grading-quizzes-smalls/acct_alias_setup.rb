# Seeds canvas_test_$SLOT: a site admin and a root account admin for the
# /accounts/self and /accounts/site_admin page aliases.
require "json"
root = Account.default
sa = Account.site_admin
tag = SecureRandom.hex(4)
mk = lambda do |name|
  u = User.create!(name:)
  [u, root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}").id]
end
sau, sap = mk.("Alias SiteAdmin")
sa.account_users.create!(user: sau)
rau, rap = mk.("Alias RootAdmin")
root.account_users.create!(user: rau)
_, plain = mk.("Alias Nobody")
puts({ root: root.id, sa_id: sa.id, root_id: root.id, sa: sap, ra: rap, nobody: plain }.to_json)
