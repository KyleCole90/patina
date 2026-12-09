# frozen_string_literal: true

# seed.rb plus grading notifications (see the notify case set).
# Prints one JSON line with the ids the cases use.
require "json"

conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!
RequestStore.clear!

root = Account.default(force_create: true)
site_admin = Account.site_admin(force_create: true)
root.update!(default_time_zone: "UTC")
Account.clear_special_account_cache!(force: true)

def make_user(root, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

sa, sa_p = make_user(root, "Site Admin")
site_admin.account_users.create!(user: sa)
admin, admin_p = make_user(root, "Admin One")
root.account_users.create!(user: admin)
teacher, teacher_p = make_user(root, "Teacher One")
s1, s1_p = make_user(root, "Student One")
s2, s2_p = make_user(root, "Student Two")
outsider, outsider_p = make_user(root, "Out Sider")

course = root.courses.create!(name: "Course One", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")
course.enroll_student(s2, enrollment_state: "active")

a1 = course.assignments.create!(title: "Essay", submission_types: "online_upload,online_text_entry", points_possible: 10, workflow_state: "published")
a2 = course.assignments.create!(title: "Empty", submission_types: "online_text_entry", points_possible: 5, workflow_state: "published")
a1.submit_homework(s1, submission_type: "online_text_entry", body: "<p>hello</p>")
att = Attachment.create!(context: s2, uploaded_data: StringIO.new("file body"), filename: "doc.txt")
a1.submit_homework(s2, submission_type: "online_upload", attachments: [att])
a3 = course.assignments.create!(title: "Draft", submission_types: "online_text_entry", points_possible: 5)
a3.unpublish!
topic = course.discussion_topics.create!(title: "Graded talk", user: teacher)
topic.assignment = course.assignments.build(title: "Graded talk", submission_types: "discussion_topic", points_possible: 5)
topic.save!
dd = topic.assignment
topic.destroy
big = root.courses.create!(name: "Big Course", workflow_state: "available")
big.enroll_teacher(teacher, enrollment_state: "active")
big.enroll_student(s1, enrollment_state: "active")
big.large_roster = true
big.save!
ab = big.assignments.create!(title: "Big one", submission_types: "online_text_entry", points_possible: 5, workflow_state: "published")
sub1 = a1.submission_for_student(s1)
sub2 = a1.submission_for_student(s2)

# grading notifications: a manually posted assignment, an auto-posted one, an
# unpublished course
%w[Submission\ Graded Submission\ Grade\ Changed Submission\ Posted].each do |n|
  Notification.create!(name: n, category: "Grading", delay_for: 0)
end
a4 = course.assignments.create!(title: "Manual", submission_types: "online_text_entry", points_possible: 10, workflow_state: "published")
a4.ensure_post_policy(post_manually: true)
uc = root.courses.create!(name: "Unpublished Course")
uc.enroll_teacher(teacher, enrollment_state: "active")
uc.enroll_student(s1, enrollment_state: "active")
au = uc.assignments.create!(title: "Hidden course one", submission_types: "online_text_entry", points_possible: 10, workflow_state: "published")
puts({
  root: root.id, site_admin: site_admin.id,
  sa_p: sa_p.id, admin_p: admin_p.id, teacher_p: teacher_p.id, s1_p: s1_p.id, s2_p: s2_p.id, outsider_p: outsider_p.id,
  teacher: teacher.id, s1: s1.id, s2: s2.id,
  course: course.id, a1: a1.id, a2: a2.id, a3: a3.id, dd: dd.id, big: big.id, ab: ab.id, sub1: sub1.id, sub2: sub2.id, a4: a4.id, uc: uc.id, au: au.id
}.to_json)
