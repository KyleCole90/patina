# frozen_string_literal: true
# Seeds slot DB for wave 11 page-k5 courses#settings K-5 branches Gate 1 HTTP parity.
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
  { id: u.id, pseudonym_id: p.id }
end

sub = root.sub_accounts.create!(name: "K5 Sub")
sub.settings[:enable_as_k5_account] = { value: true, locked: true }
root.settings[:k5_accounts] = [sub.id]
root.save!
sub.save!

kadmin = mk_user(root, "K5 Admin")
kteacher = mk_user(root, "K5 Teacher")
kstudent = mk_user(root, "K5 Student")

a_user = User.find(kadmin[:id])
t_user = User.find(kteacher[:id])
s_user = User.find(kstudent[:id])
sub.account_users.create!(user: a_user)

hr1 = sub.courses.create!(name: "Homeroom Alpha", course_code: "HR-1", workflow_state: "available", homeroom_course: true)
hr2 = sub.courses.create!(name: "Homeroom Beta", course_code: "HR-2", workflow_state: "available", homeroom_course: true)

subj = sub.courses.create!(
  name: "Science",
  course_code: "SCI-1",
  workflow_state: "available",
  homeroom_course_id: hr1.id,
  sync_enrollments_from_homeroom: true
)
subj.friendly_name = "Fun Science"
subj.course_color = "#07AB99"
subj.save!

subj2 = sub.courses.create!(
  name: "Art Studio",
  course_code: "ART-1",
  workflow_state: "available",
  homeroom_course_id: hr1.id,
  sync_enrollments_from_homeroom: true
)

sis_batch = SisBatch.create!(account: root, workflow_state: "imported")
subj_sis = sub.courses.create!(
  name: "SIS Math",
  course_code: "SIS-1",
  workflow_state: "available",
  sis_batch_id: sis_batch.id
)

classic = root.courses.create!(name: "Classic Course", course_code: "CLS-1", workflow_state: "available")

[hr1, hr2, subj, subj2, subj_sis, classic].each do |c|
  c.enroll_teacher(t_user, enrollment_state: "active")
end
subj.enroll_student(s_user, enrollment_state: "active")

puts JSON.generate({
  users: { kadmin:, kteacher:, kstudent: },
  subject: subj.id,
  homeroom: hr1.id,
  sis_subject: subj_sis.id,
  classic: classic.id,
})
