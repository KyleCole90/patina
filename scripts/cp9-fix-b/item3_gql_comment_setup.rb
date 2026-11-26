# frozen_string_literal: true
# Seeds slot DB for cp9-fix-b item 3 (CreateStudentSubmissionComment parity).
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
root.enable_feature!(:assignments_2_student)

def mk_user(root, name, short_name)
  u = User.create!(name:, short_name:, sortable_name: name)
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.gsub(/\s+/, "_")}@example.com")
  { id: u.id, pseudonym: p.id }
end

teacher = mk_user(root, "Teacher Full", "Prof Short")
s1 = mk_user(root, "Student One Full", "Stu1 Short")
s2 = mk_user(root, "Student Two Full", "Stu2 Short")
outsider = mk_user(root, "Outsider Full", "Out Short")

c = Course.create!(name: "GQL Comment Course", account: root, root_account: root, workflow_state: "available")
c.enroll_teacher(User.find(teacher[:id]), enrollment_state: "active")
c.enroll_student(User.find(s1[:id]), enrollment_state: "active")
c.enroll_student(User.find(s2[:id]), enrollment_state: "active")

asg = c.assignments.create!(title: "Essay", points_possible: 10, submission_types: "online_text_entry", workflow_state: "published")
sub1 = asg.submit_homework(User.find(s1[:id]), submission_type: "online_text_entry", body: "a1")
sub2 = asg.submit_homework(User.find(s2[:id]), submission_type: "online_text_entry", body: "a2")
# Post both submissions so teacher comments go through the Rust path (not grader-unposted fallback)
now = Time.zone.now
sub1.update!(posted_at: now)
sub2.update!(posted_at: now)

puts({
  users: { teacher:, s1:, s2:, outsider: },
  course: c.id,
  asg: asg.id,
  sub1: sub1.id,
  sub2: sub2.id,
}.to_json)
