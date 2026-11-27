# frozen_string_literal: true
# Seeds slot DB for wave 11 page-k5 K-5 user pages (w12) Gate 1 HTTP parity.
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
teacher = mk_user(root, "K Teacher")
student = mk_user(root, "K Student")
outsider = mk_user(root, "K Outsider")
t_user = User.find(teacher[:id])
s_user = User.find(student[:id])
subj = sub.courses.create!(name: "Math", course_code: "MATH-1", workflow_state: "available")
subj.enroll_teacher(t_user, enrollment_state: "active")
subj.enroll_student(s_user, enrollment_state: "active")
asg = subj.assignments.create!(title: "K Assignment", submission_types: "online_text_entry", points_possible: 10)
asg.submit_homework(s_user, body: "my answer")

cl = root.courses.create!(name: "Classic", course_code: "CL-1", workflow_state: "available")
cl.enroll_student(s_user, enrollment_state: "active")
cl_asg = cl.assignments.create!(title: "C Assignment", submission_types: "online_text_entry", points_possible: 10)
cl_asg.submit_homework(s_user, body: "classic answer")

puts JSON.generate({
  classic: cl.id, classic_assignment: cl_asg.id,
  users: { teacher:, student:, outsider: },
  subject: subj.id, assignment: asg.id,
})
