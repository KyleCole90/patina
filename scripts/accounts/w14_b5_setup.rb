# frozen_string_literal: true
# w14 batch 5: update_api parent_account_id moves (accounts_api_spec's
# parent_account_id context), with a refused destination, a loop, a
# deleted destination and a subtree with a course (still Rails).
require Rails.root.join("rust/scripts/accounts/w14_reset.rb").to_s
a1 = Account.create!(name: "root")
admin, pa = w14_user(a1, "Ad Min")
a1.account_users.create!(user: admin)
a2 = a1.sub_accounts.create!(name: "subby", sis_source_id: "sis1", root_account: a1)
a2.account_users.create!(user: admin)
sub = a1.sub_accounts.create!(name: "subaccount", root_account: a1)
child = sub.sub_accounts.create!(name: "child", root_account: a1)
gone = a1.sub_accounts.create!(name: "gone", root_account: a1)
gone.destroy
withcourse = a1.sub_accounts.create!(name: "withcourse", root_account: a1)
withcourse.courses.create!(name: "C", root_account: a1)
locked = a1.sub_accounts.create!(name: "locked", root_account: a1)
droot = Account.default
droot.account_users.create!(user: admin)
d2 = droot.sub_accounts.create!(name: "dsubby", sis_source_id: "dsis", root_account: droot)
dsub = droot.sub_accounts.create!(name: "dsub", root_account: droot)
lim, pl = w14_user(a1, "Lim Ited")
limacct = a1.sub_accounts.create!(name: "limacct", root_account: a1)
limacct.account_users.create!(user: lim)
puts({ a1: a1.id, a2: a2.id, sub: sub.id, child: child.id, gone: gone.id, withcourse: withcourse.id, locked: locked.id, limacct: limacct.id, d2: d2.id, dsub: dsub.id, droot: droot.id,
       admin: pa.id, lim: pl.id, u_admin: admin.id, u_lim: lim.id }.merge(w14_more_ids).to_json)
