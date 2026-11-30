# Seeds canvas_test_$SLOT: as_user_id by SIS-style ids.
require "json"
root = Account.default
tag = SecureRandom.hex(4)
mk = lambda do |name, **pa|
  u = User.create!(name:)
  [u, root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}", **pa)]
end
admin, ap = mk.("AU Admin")
root.account_users.create!(user: admin)
t, tp = mk.("AU Teacher")
s, sp = mk.("AU Student", sis_user_id: "AU-#{tag}", integration_id: "AUI-#{tag}")
s.update!(lti_context_id: "ltictx#{tag}")
d, dp = mk.("AU Gone", sis_user_id: "AUD-#{tag}")
dp.destroy
other = Account.create!(name: "AU other #{tag}")
o = User.create!(name: "AU other user")
other.pseudonyms.create!(user: o, unique_id: "au-other-#{tag}", sis_user_id: "AUO-#{tag}")
fu, _ = mk.("AU From")
tu, _ = mk.("AU Into")
UserMerge.from(fu).into(tu)
sa, sap = mk.("AU Site Admin")
Account.site_admin.account_users.create!(user: sa)
puts({ sa: sap.id, merged: fu.id, root: root.id, admin: ap.id, t: tp.id, s_id: s.id, sis: "AU-#{tag}", int: "AUI-#{tag}", login: "au-student-#{tag}",
       uuid: s.uuid, lti: "ltictx#{tag}", dsis: "AUD-#{tag}", osis: "AUO-#{tag}", o_uuid: o.uuid }.to_json)
