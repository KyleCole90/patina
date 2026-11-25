# frozen_string_literal: true
# Seeds slot DB with users, courses, groups, planner notes/overrides, favorites,
# nicknames, stream items, page views, and session cookies for dashboard HTTP parity.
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
root.manually_created_courses_account # pre-create so GET / doesn't create one on first load

def mk_user(root, name, admin: false)
  u = User.create!(name: name, short_name: name, sortable_name: name, features_used: "cc_prefs")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.gsub(/\s+/, '_')}@example.com")
  u.reload
  UserAccountAssociation.find_or_create_by!(user: u, account: root, depth: 0)
  root.account_users.create!(user: u) if admin
  token = u.access_tokens.create!(purpose: "http_diff").full_token
  { id: u.id, token: token, pseudonym_id: p.id }
end

admin = mk_user(root, "Admin User", admin: true)
teacher = mk_user(root, "Teacher User")
student = mk_user(root, "Student User")
clean_student = mk_user(root, "Clean Student")
observer = mk_user(root, "Observer User")
tz_student = mk_user(root, "TZ Student")
User.find(tz_student[:id]).update!(time_zone: "Asia/Tokyo")
outsider = mk_user(root, "Outsider User")
widget_student = mk_user(root, "Widget Student")
root.enable_feature!(:widget_dashboard)
User.find(widget_student[:id]).tap { |u| u.preferences[:widget_dashboard_user_preference] = true; u.save! }

c1 = Course.create!(name: "Biology 101", course_code: "BIO101", account: root, root_account: root, workflow_state: "available")
c2 = Course.create!(name: "Chemistry 201", course_code: "CHM201", account: root, root_account: root, workflow_state: "available")
c3 = Course.create!(name: "Blueprint 301", course_code: "BP301", account: root, root_account: root, workflow_state: "available")
unpub = Course.create!(name: "Draft Course", course_code: "DRF101", account: root, root_account: root, workflow_state: "claimed")
other_course = Course.create!(name: "Secret Course", course_code: "SEC101", account: root, root_account: root, workflow_state: "available")

MasterCourses::MasterTemplate.set_as_master_course(c3)

[c1, c2, c3, unpub].each do |c|
  c.enroll_teacher(User.find(teacher[:id]), enrollment_state: "active")
end
[c1, c2, c3].each do |c|
  c.enroll_student(User.find(student[:id]), enrollment_state: "active")
end
c1.enroll_student(User.find(clean_student[:id]), enrollment_state: "active")
c1.enroll_student(User.find(widget_student[:id]), enrollment_state: "active")
c1.enroll_user(User.find(observer[:id]), "ObserverEnrollment", enrollment_state: "active", associated_user_id: student[:id])
c2.enroll_student(User.find(tz_student[:id]), enrollment_state: "active")

# Course image attachment on c2 (wave 3: image_id in dashboard_cards + planner)
c2_img = c2.attachments.create!(
  display_name: "chem_banner.png",
  filename: "chem_banner.png",
  content_type: "image/png",
  size: 123,
  workflow_state: "active",
  uuid: SecureRandom.uuid
)
c2.update_column(:settings, { image_id: c2_img.id.to_s })

# Explicit favorite for teacher on c1
Favorite.create!(user_id: teacher[:id], context: c1)

# Groups for student
g1 = Group.create!(name: "Lab Group 1", context: c1)
g2 = Group.create!(name: "Lab Group 2", context: c1)
g1.add_user(User.find(student[:id]))
g2.add_user(User.find(student[:id]))
Favorite.create!(user_id: student[:id], context: g1)

# Course nickname for student on c1
User.find(student[:id]).set_preference(:course_nicknames, c1.id, "Bio Nick")

# Dashboard positions for teacher
User.find(teacher[:id]).set_dashboard_positions({ "course_#{c1.id}" => "2", "course_#{c2.id}" => "1" })

# Planner notes for student (in a fixed future date window)
note1 = PlannerNote.create!(user_id: student[:id], course: c1, title: "Read ch 1", details: "Pages 1-20", todo_date: Time.zone.parse("2026-12-01T12:00:00Z"))
note2 = PlannerNote.create!(user_id: student[:id], course: nil, title: "Personal errand", details: nil, todo_date: Time.zone.parse("2026-12-02T15:00:00Z"))

# Planner override on note1
ov1 = PlannerOverride.create!(user_id: student[:id], plannable: note1, marked_complete: true, dismissed: false)

# Stream items for student in c1 (announcement + discussion topic)
ann = c1.announcements.create!(title: "Welcome Ann", message: "Hello class", user_id: teacher[:id])
dt = c1.discussion_topics.create!(title: "Intro Disc", message: "Say hi", user_id: teacher[:id])
si_ann = StreamItem.find_or_create_by!(asset_type: "DiscussionTopic", asset_id: ann.id) { |s| s.context = c1; s.data = {} }
si_dt = StreamItem.find_or_create_by!(asset_type: "DiscussionTopic", asset_id: dt.id) { |s| s.context = c1; s.data = {} }
sii1 = StreamItemInstance.find_or_initialize_by(user_id: student[:id], stream_item_id: si_ann.id)
sii1.update!(context: c1, workflow_state: "unread", hidden: false)
sii2 = StreamItemInstance.find_or_initialize_by(user_id: student[:id], stream_item_id: si_dt.id)
sii2.update!(context: c1, workflow_state: "read", hidden: false)

# Assignment for ignore_item
assign1 = c1.assignments.create!(title: "HW 1", workflow_state: "published", submission_types: "online_text_entry")

# WikiPages with todo_date in a separate window (2026-12-20..22) for planner all_ungraded_todo_items & observer parity
c1.wiki_pages.create!(title: "C1 Pub Todo Page", body: "pub", workflow_state: "active", todo_date: Time.zone.parse("2026-12-20T12:00:00Z"))
c1.wiki_pages.create!(title: "C1 Draft Todo Page", body: "draft", workflow_state: "unpublished", todo_date: Time.zone.parse("2026-12-21T12:00:00Z"))
c2.wiki_pages.create!(title: "C2 Pub Todo Page", body: "pub2", workflow_state: "active", todo_date: Time.zone.parse("2026-12-22T12:00:00Z"))

# Wave 3 fixtures on c2 (outside clean_student's courses so HTML parity stays clean):
# 1. Missing submission + planner override
assign_missing = c2.assignments.create!(
  title: "Past Due Lab",
  due_at: 2.days.ago.change(usec: 0),
  points_possible: 10,
  workflow_state: "published",
  submission_types: "online_text_entry"
)
PlannerOverride.create!(user_id: student[:id], plannable: assign_missing, marked_complete: false, dismissed: true)
# 2. Upcoming assignment (student submits? no -> todo submitting + upcoming; tz_student submits -> teacher todo grading)
assign_upcoming = c2.assignments.create!(
  title: "Upcoming Chem Quiz",
  due_at: 2.days.from_now.change(usec: 0),
  points_possible: 25,
  workflow_state: "published",
  submission_types: "online_text_entry"
)
assign_upcoming.submit_homework(User.find(tz_student[:id]), submission_type: "online_text_entry", body: "My answer")
# 3. Upcoming calendar event
c2.calendar_events.create!(
  title: "Chem Review Session",
  start_at: 3.days.from_now.change(usec: 0),
  end_at: (3.days.from_now + 1.hour).change(usec: 0)
)
# 4. Planner items in 2026-12-15..2026-12-25: assignment, calendar event, ungraded discussion
c2.assignments.create!(
  title: "Dec Chem Project",
  due_at: Time.zone.parse("2026-12-17T15:00:00Z"),
  points_possible: 50,
  workflow_state: "published",
  submission_types: "online_text_entry"
)
c2.calendar_events.create!(
  title: "Dec Lab Meetup",
  start_at: Time.zone.parse("2026-12-18T10:00:00Z"),
  end_at: Time.zone.parse("2026-12-18T11:00:00Z")
)
c2.discussion_topics.create!(
  title: "Dec Ungraded Discussion",
  message: "Discuss",
  user_id: teacher[:id],
  todo_date: Time.zone.parse("2026-12-19T12:00:00Z")
)

# PageView + AssetUserAccess for history
aua1 = AssetUserAccess.create!(
  user_id: student[:id],
  context: c1,
  asset_code: "assignments:course_#{c1.id}",
  asset_category: "assignments",
  display_name: "Assignments",
  last_access: Time.now.utc
)
aua_file = AssetUserAccess.create!(
  user_id: student[:id],
  context: c1,
  asset_code: "attachment_99",
  asset_category: "files",
  display_name: "syllabus.pdf",
  last_access: Time.now.utc
)
PageView.create!(
  request_id: SecureRandom.uuid,
  user_id: student[:id],
  context: c1,
  asset_user_access_id: aua1.id,
  url: "http://www.example.com/courses/#{c1.id}/assignments",
  interaction_seconds: 12.5,
  created_at: 1.hour.ago
)
PageView.create!(
  request_id: SecureRandom.uuid,
  user_id: student[:id],
  context: c1,
  asset_user_access_id: aua_file.id,
  url: "http://www.example.com/courses/#{c1.id}/files/99?verifier=secret123&wrap=1",
  interaction_seconds: 5.0,
  created_at: 2.hours.ago
)
PageView.create!(
  request_id: SecureRandom.uuid,
  user_id: student[:id],
  context: c1,
  asset_user_access_id: aua1.id,
  url: "http://www.example.com/api/v1/courses/#{c1.id}/assignments",
  interaction_seconds: 1.0,
  created_at: 3.hours.ago
)

# Force clean_student browser_locale="en" so GET / doesn't mutate on first call
User.where(id: [admin[:id], teacher[:id], student[:id], clean_student[:id], observer[:id], tz_student[:id], outsider[:id], widget_student[:id]]).update_all(browser_locale: "en")

puts JSON.generate({
  root_id: root.id,
  admin: admin,
  teacher: teacher,
  student: student,
  clean_student: clean_student,
  observer: observer,
  tz_student: tz_student,
  outsider: outsider,
  widget_student: widget_student,
  c1: c1.id,
  c2: c2.id,
  c3: c3.id,
  unpub: unpub.id,
  other_course: other_course.id,
  g1: g1.id,
  g2: g2.id,
  note1: note1.id,
  note2: note2.id,
  ov1: ov1.id,
  si_ann: si_ann.id,
  assign1: assign1.id,
})
