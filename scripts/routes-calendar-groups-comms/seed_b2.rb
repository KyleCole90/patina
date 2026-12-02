# frozen_string_literal: true

# Gate 1 seed for Batch 2 (HTML/web pages) + Batch 3 (Atom feeds).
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
DeveloperKey.instance_variable_set(:@special_keys, {})

def make_user(root, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  cc = u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p, cc]
end

admin, admin_p, _ = make_user(root, "Site Admin")
site_admin.account_users.create!(user: admin)
root.account_users.create!(user: admin)

teacher, teacher_p, _ = make_user(root, "Teacher One")
s1, s1_p, _ = make_user(root, "Student One")
s2, s2_p, _ = make_user(root, "Student Two")
outsider, outsider_p, _ = make_user(root, "Out Sider")

pending_u = User.create!(name: "Pending User", workflow_state: "creation_pending")
pending_cc = pending_u.communication_channels.create!(path: "pending@example.com", path_type: "email", workflow_state: "unconfirmed")

course = root.courses.create!(name: "Course One", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")
course.enroll_student(s2, enrollment_state: "active")

t = Time.zone.parse("2026-05-10 15:00:00")
cat = course.group_categories.create!(name: "Projects")
acct_cat = root.group_categories.create!(name: "Clubs")
group = course.groups.create!(name: "Team A", group_category: cat)
group.add_user(s1, "accepted")
invite_m = group.group_memberships.create!(user: s2, workflow_state: "invited")
acct_group = root.groups.create!(name: "Account Club", group_category: acct_cat)

event = course.calendar_events.create!(title: "Lecture", start_at: t, end_at: t + 1.hour)
group_event = group.calendar_events.create!(title: "Team Sync", start_at: t, end_at: t + 1.hour)
user_event = teacher.calendar_events.create!(title: "Personal Note", start_at: t, end_at: t + 1.hour)
acct_event = root.calendar_events.create!(title: "Campus Holiday", start_at: t, end_at: t + 1.hour)

group_topic = group.discussion_topics.create!(title: "Group Chat", message: "Hello team", user: s1, workflow_state: "active")
group_ann = group.announcements.create!(title: "Group Notice", message: "Heads up", user: teacher)
group_page = group.wiki_pages.create!(title: "Team Notes", body: "<p>Notes</p>", workflow_state: "active")

conv = Conversation.initiate([teacher, s1], false, context: course)
conv.add_message(teacher, "Welcome to Course One")

AssetUserAccess.create!(
  user: s1, context: course, root_account_id: root.id,
  asset_code: "calendar_event_#{event.id}", asset_group_code: "calendar",
  asset_category: "calendar", action_level: "view", view_score: 2.0,
  display_name: "Lecture", membership_type: "StudentEnrollment",
  last_access: Time.zone.parse("2026-05-04 11:00:00")
)

require "base64"
require "openssl"
snippet_b64 = Base64.strict_encode64("<p>Hello Snippet</p>")
snippet_sig = Canvas::Security.hmac_sha1(snippet_b64)

puts({
  root: root.id, account: root.id, course: course.id,
  admin_p: admin_p.id, teacher_p: teacher_p.id, s1_p: s1_p.id, s2_p: s2_p.id, outsider_p: outsider_p.id,
  admin_u: admin.id, teacher_u: teacher.id, s1_u: s1.id, s2_u: s2.id, outsider_u: outsider.id,
  cat: cat.id, acct_cat: acct_cat.id, group: group.id, acct_group: acct_group.id,
  group_uuid: group.uuid, teacher_uuid: teacher.uuid, invite_uuid: invite_m.uuid,
  event: event.id, group_event: group_event.id, user_event: user_event.id, acct_event: acct_event.id,
  group_topic: group_topic.id, group_ann: group_ann.id, group_page: group_page.id,
  pending_nonce: pending_cc.confirmation_code,
  snippet_b64:, snippet_sig:
}.to_json)
