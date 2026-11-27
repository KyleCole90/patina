# frozen_string_literal: true
# Seeds slot DB for wave 11 page-k5 horizon courses (w12) Gate 1 HTTP parity.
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

root.enable_feature!(:horizon_course_setting)
teacher = mk_user(root, "H Teacher")
student = mk_user(root, "H Student")
outsider = mk_user(root, "H Outsider")
t_user = User.find(teacher[:id])
s_user = User.find(student[:id])

h = root.courses.create!(name: "Career Course", course_code: "CAR-1", workflow_state: "available")
h.update!(syllabus_body: "<p>Overview text</p>")
h.enroll_teacher(t_user, enrollment_state: "active")
h.enroll_student(s_user, enrollment_state: "active")
asg = h.assignments.create!(title: "H Assignment", submission_types: "online_text_entry")
quiz = h.quizzes.create!(title: "H Quiz")
topic = h.discussion_topics.create!(title: "H Topic", message: "hi")
ann = h.announcements.create!(title: "H Announcement", message: "news")
page = h.wiki_pages.create!(title: "H Page", body: "body")
m = h.context_modules.create!(name: "Unit 1")
m.add_item(id: asg.id, type: "assignment")
m.add_item(id: quiz.id, type: "quiz")
m.add_item(id: page.id, type: "wiki_page")
m.add_item(type: "context_module_sub_header", title: "Sub")
m.add_item(type: "external_url", url: "http://example.com/x", title: "Ext", indent: 2)
m.save!
h.update!(horizon_course: true)

# horizon_course column set, but the course's account has the flag off
sub = root.sub_accounts.create!(name: "No Career")
sub.disable_feature!(:horizon_course_setting)
off = sub.courses.create!(name: "Off Course", course_code: "OFF-1", workflow_state: "available")
off.update_column(:horizon_course, true)
off.enroll_teacher(t_user, enrollment_state: "active")
off.context_modules.create!(name: "Off Unit")

# a homeroom course in an account that isn't K-5 (course_settings_spec)
hr = root.courses.create!(name: "Plain Homeroom", course_code: "HR-1", workflow_state: "available", homeroom_course: true)
hr.enroll_teacher(t_user, enrollment_state: "active")

cl = root.courses.create!(name: "Classic", course_code: "CL-1", workflow_state: "available", syllabus_body: "<p>x</p>")
cl.enroll_teacher(t_user, enrollment_state: "active")
cl_ann = cl.announcements.create!(title: "C Announcement", message: "news")

puts JSON.generate({
  classic: cl.id, classic_announcement: cl_ann.id,
  users: { teacher:, student:, outsider: },
  horizon: h.id, topic: topic.id, announcement: ann.id, off: off.id, homeroom: hr.id,
})
