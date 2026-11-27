# frozen_string_literal: true
# Seeds slot DB for wave 11 page-k5 K-5 calendar and account settings Gate 1 HTTP parity.
require "json"
require Rails.root.join("spec/support/test_database_utils").to_s

conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map do |t|
  "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})"
end
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction do
  conn.execute("SET LOCAL session_replication_role = replica")
  dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") }
end
Account.ensure_dummy_root_account
Rails.cache.clear
LocalCache.reset
MultiCache.reset
Setting.reset_cache!
Account.clear_special_account_cache!(force: true)

Account.site_admin
root = Account.default
root.manually_created_courses_account

def mk_user(root, name)
  u = User.create!(name: name, short_name: name, sortable_name: name, features_used: "cc_prefs")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.gsub(/\s+/, '_')}@example.com")
  u.reload
  UserAccountAssociation.find_or_create_by!(user: u, account: root, depth: 0)
  token = u.access_tokens.create!(purpose: "w11_k5_cal_acct").full_token
  { id: u.id, token: token, pseudonym_id: p.id }
end

sub = root.sub_accounts.create!(name: "K5 Sub")
sub.settings[:enable_as_k5_account] = { value: true, locked: true }
sub.account_calendar_visible = true
root.settings[:k5_accounts] = [sub.id]
root.save!
sub.save!

kadmin = mk_user(root, "K5 Admin")
kteacher = mk_user(root, "K5 Teacher")
kstudent = mk_user(root, "K5 Student")
outsider = mk_user(root, "Plain Outsider")

admin_user = User.find(kadmin[:id])
root.account_users.create!(user: admin_user)
sub.account_users.create!(user: admin_user)

t_user = User.find(kteacher[:id])
s_user = User.find(kstudent[:id])

k5_course = sub.courses.create!(name: "Science", workflow_state: "available")
k5_friendly = sub.courses.create!(name: "Math 101", workflow_state: "available")
k5_friendly.friendly_name = "Sunny Math"
k5_friendly.save!
k5_homeroom = sub.courses.create!(name: "Ms Frizzle Homeroom", workflow_state: "available", homeroom_course: true)

k5_course.enroll_teacher(t_user, enrollment_state: "active")
k5_course.enroll_student(s_user, enrollment_state: "active")
k5_course.enroll_teacher(admin_user, enrollment_state: "active")
k5_friendly.enroll_teacher(t_user, enrollment_state: "active")
k5_homeroom.enroll_teacher(t_user, enrollment_state: "active")

puts JSON.generate({
  users: { kadmin:, kteacher:, kstudent:, outsider: },
  root_account: root.id,
  sub_account: sub.id,
})
