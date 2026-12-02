# frozen_string_literal: true

# Extended Gate 1 seed for rcgc-tail (web writes, bulk comm channels,
# imports, undelete, HTML pages, atom feeds). Prints one JSON line.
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
root.settings[:allow_assign_to_differentiation_tags] = { value: true, locked: false }
root.save!
Account.clear_special_account_cache!(force: true)
DeveloperKey.instance_variable_set(:@special_keys, {})

def make_user(root, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  cc = u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p, cc]
end

admin, admin_p, _admin_cc = make_user(root, "Site Admin")
site_admin.account_users.create!(user: admin)
root.account_users.create!(user: admin)

teacher, teacher_p, _teacher_cc = make_user(root, "Teacher One")
teacher_cc2 = teacher.communication_channels.create!(path: "teacher.alt@example.com", path_type: "email", workflow_state: "active")

s1, s1_p, _s1_cc = make_user(root, "Student One")
s1_bounced = s1.communication_channels.create!(path: "bounced@example.com", path_type: "email", workflow_state: "active",
                                               bounce_count: 2, last_bounce_at: Time.zone.parse("2026-05-01 10:00:00"))
s1_push = s1.communication_channels.create!(path: "push", path_type: "push", workflow_state: "active")

s2, s2_p, _s2_cc = make_user(root, "Student Two")
s2_unconf = s2.communication_channels.create!(path: "unconf@example.com", path_type: "email", workflow_state: "unconfirmed")

outsider, outsider_p, _outsider_cc = make_user(root, "Out Sider")

course = root.courses.create!(name: "Course One", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")
course.enroll_student(s2, enrollment_state: "active")

t = Time.zone.parse("2026-05-10 15:00:00")
cat = course.group_categories.create!(name: "Projects")
acct_cat = root.group_categories.create!(name: "Clubs")
group = course.groups.create!(name: "Team A", group_category: cat)
group.add_user(s1, "accepted")
acct_group = root.groups.create!(name: "Account Club", group_category: acct_cat)

event = course.calendar_events.create!(title: "Lecture", start_at: t, end_at: t + 1.hour)
group_event = group.calendar_events.create!(title: "Team Sync", start_at: t, end_at: t + 1.hour)
user_event = teacher.calendar_events.create!(title: "Personal Note", start_at: t, end_at: t + 1.hour)
acct_event = root.calendar_events.create!(title: "Campus Holiday", start_at: t, end_at: t + 1.hour)

del_cat = course.group_categories.create!(name: "Old Projects")
del_cat.destroy!
del_ag = course.assignment_groups.create!(name: "Old Labs")
del_ag.destroy!

puts({
  root: root.id, account: root.id, course: course.id,
  admin_p: admin_p.id, teacher_p: teacher_p.id, s1_p: s1_p.id, s2_p: s2_p.id, outsider_p: outsider_p.id,
  admin_u: admin.id, teacher_u: teacher.id, s1_u: s1.id, s2_u: s2.id, outsider_u: outsider.id,
  cat: cat.id, acct_cat: acct_cat.id, group: group.id, acct_group: acct_group.id,
  event: event.id, group_event: group_event.id, user_event: user_event.id, acct_event: acct_event.id,
  teacher_cc2: teacher_cc2.id, s1_bounced: s1_bounced.id, s1_push: s1_push.id, s2_unconf: s2_unconf.id,
  del_cat: del_cat.id, del_ag: del_ag.id
}.to_json)
