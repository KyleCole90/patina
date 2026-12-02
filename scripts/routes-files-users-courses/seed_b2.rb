# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for Batch 2 routes-files-users-courses Gate 1.
# Extends Batch 1 fixtures with image+thumbnail, subfolder, user_service,
# account_notification, concluded course, second section, observer, and graded submission.
require "json"
require "stringio"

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
root.settings = (root.settings || {}).merge(
  enable_offline_web_export: { value: true, locked: false }
)
root.save!
root.canvas_authentication_provider.update!(self_registration: "observer")
root.enable_feature!(:youtube_migration)
Account.clear_special_account_cache!(force: true)
DeveloperKey.instance_variable_set(:@special_keys, {})

def make_user(root, name, state: "registered")
  u = User.create!(name:, workflow_state: state)
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  cc = u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active") unless state == "creation_pending"
  [u, p, cc]
end

admin, admin_p, _ = make_user(root, "Admin One")
root.account_users.create!(user: admin)
teacher, teacher_p, _ = make_user(root, "Teacher One")
s1, s1_p, s1_cc = make_user(root, "Student One")
s1_p2 = s1.pseudonyms.create!(account: root, unique_id: "student.one.alt@example.com", password: "password123", password_confirmation: "password123")
s2, s2_p, _ = make_user(root, "Student Two")
obs, obs_p, _ = make_user(root, "Observer One")
outsider, outsider_p, _ = make_user(root, "Out Sider")

course = root.courses.create!(name: "Course One", course_code: "CS101", workflow_state: "available")
course.settings = (course.settings || {}).merge(enable_offline_web_export: true)
course.save!
course.enroll_teacher(teacher, enrollment_state: "active")
e_s1 = course.enroll_student(s1, enrollment_state: "active")
course.enroll_student(s2, enrollment_state: "active")
e_obs = course.enroll_user(obs, "ObserverEnrollment", enrollment_state: "active")
sec2 = course.course_sections.create!(name: "Section Two")

concluded_course = root.courses.create!(name: "Old Course", workflow_state: "completed")

group = course.groups.create!(name: "Team A", group_category: course.group_categories.create!(name: "Projects"))
group.add_user(s1, "accepted")

topic = course.discussion_topics.create!(title: "Topic One", message: "<p>Hello</p>", user: teacher)
entry = topic.discussion_entries.create!(user: s1, message: "Student reply")
grp_topic = group.discussion_topics.create!(title: "Group Topic", message: "<p>Grp</p>", user: s1)
grp_entry = grp_topic.discussion_entries.create!(user: s1, message: "Group reply")

# Graded submission for s1
asg = course.assignments.create!(title: "HW 1", points_possible: 10, workflow_state: "published")
sub = asg.submit_homework(s1, submission_type: "online_text_entry", body: "answer")
asg.grade_student(s1, grade: "9", grader: teacher)

# User service + AccountNotification
us = s1.user_services.create!(service: "twitter", service_user_id: "12345", service_user_name: "s1_tw", workflow_state: "active")
an = AccountNotification.create!(account: root, user: admin, subject: "Notice", message: "Hello", start_at: 1.day.ago, end_at: 1.day.from_now)

# Files & folders
def make_att(context, folder, filename, body, content_type: "text/plain", locked: false)
  att = context.attachments.new(
    filename:, display_name: filename, content_type:, folder:, uploaded_data: StringIO.new(body)
  )
  att.locked = locked
  att.save!
  att
end

c_root = Folder.root_folders(course).first
c_sub = c_root.sub_folders.create!(name: "sub", context: course)
c_file = make_att(course, c_root, "hello.txt", "hello course file")
c_locked = make_att(course, c_root, "locked.txt", "secret locked", locked: true)
# 1x1 transparent PNG
png_bytes = "\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x06\x00\x00\x00\x1f\x15\xc4\x89\x00\x00\x00\nIDATx\x9cc\x00\x01\x00\x00\x05\x00\x01\r\n-\xb4\x00\x00\x00\x00IEND\xaeB`\x82".b
c_img = make_att(course, c_root, "pic.png", png_bytes, content_type: "image/png")

g_root = Folder.root_folders(group).first
g_file = make_att(group, g_root, "grp.txt", "hello group file")
a_root = Folder.root_folders(root).first
a_file = make_att(root, a_root, "acct.txt", "hello account file")
u_root = Folder.root_folders(s1).first
u_file = make_att(s1, u_root, "mine.txt", "s1 private file")

puts({
  root: root.id,
  admin_p: admin_p.id, teacher_p: teacher_p.id, s1_p: s1_p.id, s1_p2: s1_p2.id, s2_p: s2_p.id, outsider_p: outsider_p.id,
  admin_id: admin.id, teacher_id: teacher.id, s1_id: s1.id, s2_id: s2.id, outsider_id: outsider.id,
  s1_cc: s1_cc.id, user_service: us.id, acct_notif: an.id,
  course: course.id, concluded_course: concluded_course.id, sec2: sec2.id, e_s1: e_s1.id, e_obs: e_obs.id,
  group: group.id, topic: topic.id, entry: entry.id, grp_topic: grp_topic.id, grp_entry: grp_entry.id,
  c_root: c_root.id, c_sub_folder: c_sub.id, g_root: g_root.id, a_root: a_root.id, u_root: u_root.id,
  c_file: c_file.id, c_locked: c_locked.id, c_img: c_img.id,
  g_file: g_file.id, a_file: a_file.id, u_file: u_file.id,
}.to_json)
