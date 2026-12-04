# frozen_string_literal: true

# student-view gate 1 seed: a course with a teacher, a student, its test
# student, a group, a conference, a collaboration and an eportfolio.
# The "sv" session (teacher in Student View) is made by diff.py.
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
Account.site_admin(force_create: true)
root.update!(default_time_zone: "UTC")
Account.clear_special_account_cache!(force: true)

def make_user(root, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

teacher, teacher_p = make_user(root, "Teacher One")
s1, s1_p = make_user(root, "Student One")
course = root.courses.create!(name: "SV Course", course_code: "SV101", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")
fake = course.student_view_student
fake_p = fake.pseudonyms.first
cat = course.group_categories.create!(name: "Projects")
group = course.groups.create!(name: "Team A", group_category: cat)
group.add_user(s1, "accepted")
group.add_user(fake, "accepted")
PluginSetting.create!(name: "big_blue_button", settings: { domain: "bbb.example.com", secret: "secret", recording_enabled: true })
PluginSetting.create!(name: "etherpad", settings: { domain: "etherpad.example.com" })
conf = course.web_conferences.create!(title: "Course Conf", conference_type: "BigBlueButton", user: teacher)
gconf = group.web_conferences.create!(title: "Group Conf", conference_type: "BigBlueButton", user: s1)
collab = EtherpadCollaboration.create!(context: course, title: "Pad", user: teacher)
gcollab = EtherpadCollaboration.create!(context: group, title: "Group Pad", user: s1)
port = Eportfolio.create!(user: s1, name: "S1 Portfolio")
topic = course.discussion_topics.create!(title: "Topic", message: "<p>hi</p>", user: teacher)
asg = course.assignments.create!(title: "Essay", submission_types: "online_text_entry", points_possible: 10, workflow_state: "published")
mod = course.context_modules.create!(name: "Week 1")
User.update_account_associations([teacher.id, s1.id, fake.id])

puts({
  root: root.id, account: root.id,
  course: course.id, group: group.id, cat: cat.id,
  teacher: teacher.id, teacher_p: teacher_p.id,
  s1: s1.id, s1_p: s1_p.id,
  fake: fake.id, fake_p: fake_p&.id,
  conf: conf.id, gconf: gconf.id, collab: collab.id, gcollab: gcollab.id,
  port: port.id, topic: topic.id, asg: asg.id, mod: mod.id,
  s1_cc: s1.communication_channels.first.id,
  s1_pseudo: s1_p.id,
}.to_json)
