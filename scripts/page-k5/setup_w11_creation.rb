# frozen_string_literal: true
# Seeds slot DB for wave 11 page-k5: K-5 course creation settings & user_profile API Gate 1 parity.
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
root.enable_feature!(:create_course_subaccount_picker)
root.settings[:teachers_can_create_courses] = true
root.settings[:students_can_create_courses] = true
root.settings[:teachers_can_create_courses_anywhere] = false
root.settings[:students_can_create_courses_anywhere] = false

sub = root.sub_accounts.create!(name: "K5 Sub")
sub.settings[:enable_as_k5_account] = { value: true, locked: true }
sub.save!

sub_classic = root.sub_accounts.create!(name: "K5 Classic Font Sub")
sub_classic.settings[:enable_as_k5_account] = { value: true, locked: true }
sub_classic.settings[:use_classic_font_in_k5] = { value: true, locked: true }
sub_classic.save!

root.settings[:k5_accounts] = [sub.id, sub_classic.id]
root.settings[:k5_classic_font_accounts] = [sub_classic.id]
root.save!

def mk_user(root, name)
  u = User.create!(name: name, short_name: name, sortable_name: name, features_used: "cc_prefs")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.gsub(/\s+/, '_')}@example.com")
  u.reload
  UserAccountAssociation.find_or_create_by!(user: u, account: root, depth: 0)
  token = u.access_tokens.create!(purpose: "w11_k5_creation").full_token
  { id: u.id, token: token, pseudonym_id: p.id }
end

kteacher = mk_user(root, "K5 Teacher")
kstudent = mk_user(root, "K5 Student")
kclassic = mk_user(root, "K5 Classic")
plain = mk_user(root, "Plain Teacher")

t_user = User.find(kteacher[:id])
s_user = User.find(kstudent[:id])
c_user = User.find(kclassic[:id])
p_user = User.find(plain[:id])

subj = sub.courses.create!(name: "Science", course_code: "SCI-1", workflow_state: "available")
cf_course = sub_classic.courses.create!(name: "Reading", course_code: "RDG-1", workflow_state: "available")
plain_course = root.courses.create!(name: "History", course_code: "HIS-1", workflow_state: "available")

subj.enroll_teacher(t_user, enrollment_state: "active")
subj.enroll_student(s_user, enrollment_state: "active")
cf_course.enroll_teacher(c_user, enrollment_state: "active")
plain_course.enroll_teacher(p_user, enrollment_state: "active")

puts JSON.generate({
  users: { kteacher:, kstudent:, kclassic:, plain: },
  subject: subj.id,
  plain_course: plain_course.id,
})
