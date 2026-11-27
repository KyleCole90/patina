# frozen_string_literal: true
# Seeds slot DB for wave 11 page-k5 K-5 subject & homeroom course subpages Gate 1 HTTP parity.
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

kteacher = mk_user(root, "K5 Teacher")
kstudent = mk_user(root, "K5 Student")
outsider = mk_user(root, "Plain Outsider")

t_user = User.find(kteacher[:id])
s_user = User.find(kstudent[:id])

subj = sub.courses.create!(name: "Science", course_code: "SCI-1", workflow_state: "available", syllabus_body: "Bring goggles")
friendly = sub.courses.create!(name: "Math 101", course_code: "MTH-1", workflow_state: "available")
friendly.friendly_name = "Sunny Math"
friendly.save!
homeroom = sub.courses.create!(name: "Ms Frizzle Homeroom", course_code: "HR-1", workflow_state: "available", homeroom_course: true, syllabus_body: "Homeroom rules")

subj.enroll_teacher(t_user, enrollment_state: "active")
subj.enroll_student(s_user, enrollment_state: "active")
friendly.enroll_teacher(t_user, enrollment_state: "active")
homeroom.enroll_teacher(t_user, enrollment_state: "active")
homeroom.enroll_student(s_user, enrollment_state: "active")

topic = subj.discussion_topics.create!(title: "Weekly Question", message: "<p>Discuss gravity</p>", user: t_user, workflow_state: "active")
hr_ann = homeroom.announcements.create!(title: "Homeroom Welcome", message: "<p>Welcome class</p>", user: t_user, workflow_state: "active")
asg = subj.assignments.create!(
  title: "Lab 1",
  description: "<p>Do the lab</p>",
  points_possible: 10,
  submission_types: "online_text_entry",
  workflow_state: "published"
)
asg.submit_homework(s_user, submission_type: "online_text_entry", body: "My lab report")

puts JSON.generate({
  users: { kteacher:, kstudent:, outsider: },
  subject: subj.id,
  friendly: friendly.id,
  homeroom: homeroom.id,
  topic: topic.id,
  hr_ann: hr_ann.id,
  assignment: asg.id,
})
