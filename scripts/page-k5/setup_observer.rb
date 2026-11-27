# frozen_string_literal: true
# Seeds slot DB for wave 10 page-k5 K-5 observer links Gate 1 HTTP parity.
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
  token = u.access_tokens.create!(purpose: "w10_page_k5_obs").full_token
  { id: u.id, token: token, pseudonym_id: p.id }
end

sub = root.sub_accounts.create!(name: "K5 Sub")
sub2 = root.sub_accounts.create!(name: "K5 Classic Sub")
[sub, sub2].each { |a| a.settings[:enable_as_k5_account] = { value: true, locked: true } }
sub2.settings[:use_classic_font_in_k5] = { value: true, locked: true }
root.settings[:k5_accounts] = [sub.id, sub2.id]
root.settings[:k5_classic_font_accounts] = [sub2.id]
root.save!
sub.save!
sub2.save!

k5_subj = sub.courses.create!(name: "Math", workflow_state: "available")
k5_home = sub.courses.create!(name: "Homeroom", workflow_state: "available", homeroom_course: true)
k5_classic = sub2.courses.create!(name: "Art", workflow_state: "available")
plain = root.courses.create!(name: "Plain", workflow_state: "available")

k5_subj.wiki_pages.create!(title: "Front Page", body: "<p>Math overview</p>").set_as_front_page!

student_a = mk_user(root, "Alpha Student")
student_b = mk_user(root, "Beta Student")
student_plain = mk_user(root, "Zeta Plain")
obs_single = mk_user(root, "Single Observer")
obs_multi = mk_user(root, "Multi Observer")
obs_also_student = mk_user(root, "Both Observer")
outsider = mk_user(root, "Plain Outsider")

ua = User.find(student_a[:id])
ub = User.find(student_b[:id])
up = User.find(student_plain[:id])
os = User.find(obs_single[:id])
om = User.find(obs_multi[:id])
ob = User.find(obs_also_student[:id])
uo = User.find(outsider[:id])

k5_subj.enroll_student(ua, enrollment_state: "active")
k5_home.enroll_student(ua, enrollment_state: "active")
k5_subj.enroll_student(ub, enrollment_state: "active")
k5_classic.enroll_student(ub, enrollment_state: "active")
plain.enroll_student(up, enrollment_state: "active")
plain.enroll_student(uo, enrollment_state: "active")

# Link observers via UserObservationLink + ObserverEnrollments
UserObservationLink.create!(student: ua, observer: os, root_account: root)
k5_subj.enroll_user(os, "ObserverEnrollment", associated_user_id: ua.id, enrollment_state: "active")
k5_home.enroll_user(os, "ObserverEnrollment", associated_user_id: ua.id, enrollment_state: "active")

[ua, ub, up].each { |st| UserObservationLink.create!(student: st, observer: om, root_account: root) }
k5_subj.enroll_user(om, "ObserverEnrollment", associated_user_id: ua.id, enrollment_state: "active")
k5_home.enroll_user(om, "ObserverEnrollment", associated_user_id: ua.id, enrollment_state: "active")
k5_subj.enroll_user(om, "ObserverEnrollment", associated_user_id: ub.id, enrollment_state: "active")
k5_classic.enroll_user(om, "ObserverEnrollment", associated_user_id: ub.id, enrollment_state: "active")
plain.enroll_user(om, "ObserverEnrollment", associated_user_id: up.id, enrollment_state: "active")

UserObservationLink.create!(student: ua, observer: ob, root_account: root)
k5_subj.enroll_student(ob, enrollment_state: "active")
k5_subj.enroll_user(ob, "ObserverEnrollment", associated_user_id: ua.id, enrollment_state: "active")

puts JSON.generate({
  users: { student_a:, student_b:, student_plain:, obs_single:, obs_multi:, obs_also_student:, outsider: },
  courses: { k5_subj: k5_subj.id, k5_classic: k5_classic.id, plain: plain.id },
})
