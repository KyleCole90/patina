# frozen_string_literal: true
# Setup for wave 10 Gate 1: POST/PUT /accounts/:id (accounts#update)
require "json"

root = Account.default
root.settings = {}
root.allowed_services = nil
root.default_time_zone = nil
root.default_storage_quota = nil
root.default_user_storage_quota = nil
root.default_group_storage_quota = nil
root.allow_sis_import = true
root.save!
TermsOfService.where(account_id: root.id).delete_all
TermsOfServiceContent.where(account_id: root.id).delete_all

sub = root.sub_accounts.where(name: ["W10 Update Sub", "W10 Update Sub (edited)"]).first_or_initialize
sub.name = "W10 Update Sub"
sub.settings = {}
sub.save!

admin_user = User.create!(name: "W10 Admin")
admin_p = admin_user.pseudonyms.create!(unique_id: "w10_upd_admin_#{Time.now.to_i}@example.com", account: root)
root.account_users.create!(user: admin_user)

sa = Account.site_admin
sa_user = User.create!(name: "W10 SiteAdmin")
sa_p = sa_user.pseudonyms.create!(unique_id: "w10_upd_sa_#{Time.now.to_i}@example.com", account: root)
sa.account_users.create!(user: sa_user)

student_user = User.create!(name: "W10 Student")
student_p = student_user.pseudonyms.create!(unique_id: "w10_upd_student_#{Time.now.to_i}@example.com", account: root)

puts({
  account: root.id,
  sub: sub.id,
  users: {
    admin: { id: admin_user.id, pseudonym: admin_p.id },
    site_admin: { id: sa_user.id, pseudonym: sa_p.id },
    student: { id: student_user.id, pseudonym: student_p.id }
  }
}.to_json)
