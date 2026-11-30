# frozen_string_literal: true
# w14 batch 1: account_notifications malformed dates, update_api
# account[services], /accounts/:id/groups/ with a trailing slash.
require Rails.root.join("rust/scripts/accounts/w14_reset.rb").to_s
root = Account.default
admin, pa = w14_user(root, "Ad Min")
root.account_users.create!(user: admin)
stu, ps = w14_user(root, "Stu Dent")
sub = root.sub_accounts.create!(name: "Sub")
sub_admin, psa = w14_user(root, "Sub Admin")
sub.account_users.create!(user: sub_admin)
site_admin_user, psite = w14_user(Account.site_admin, "Site Person")
Account.site_admin.account_users.create!(user: site_admin_user)
lim_user, plim = w14_user(Account.site_admin, "Site Limited")
role = Account.site_admin.roles.create!(name: "NoMessages", base_role_type: "AccountMembership")
Account.site_admin.role_overrides.create!(role:, permission: "read_messages", enabled: false)
Account.site_admin.account_users.create!(user: lim_user, role:)
gc = root.group_categories.create!(name: "Cat")
root.groups.create!(name: "G1", group_category: gc)
w14_extra = { gc: gc.id, u_site_lim: lim_user.id }
puts({ account_id: root.id, sub: sub.id, site: Account.site_admin.id, admin: pa.id, stu: ps.id, sub_admin: psa.id,
       site_admin: psite.id, site_lim: plim.id, u_admin: admin.id, u_stu: stu.id, u_sub_admin: sub_admin.id, u_site: site_admin_user.id }.merge(w14_extra).to_json)
