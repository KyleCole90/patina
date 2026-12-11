# frozen_string_literal: true

# Gate 1 seed for wave 22 calendar-dash (from w21 calendar-notify):
# multi-course AG, section sub-context AG, group-category AG, slot delete &
# last-slot cascade, rrule series create/update, child_event_data create/update,
# and admin-edited user-context calendar events.
require "json"
conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Setting.reset_cache!
RequestStore.clear!
Account.clear_special_account_cache!(force: true)
root = Account.default(force_create: true)
Account.site_admin(force_create: true)
Account.clear_special_account_cache!(force: true)
DeveloperKey.instance_variable_set(:@special_keys, {})

def make_user(acct, name, channel: true)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: acct, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: "#{name.downcase.tr(" ", ".")}@example.com").confirm! if channel
  u.preferences
  u.save!
  [u, p]
end

# K5 root with a sub-account calendar (auto) and one the student enables
root.settings[:enable_as_k5_account] = { value: true }
root.settings[:calendar_contexts_limit] = 7
root.save!
sub = root.sub_accounts.create!(name: "Elementary Sub", account_calendar_visible: true, account_calendar_subscription_type: "auto")
sub2 = root.sub_accounts.create!(name: "Other Sub", account_calendar_visible: true)
sub3 = root.sub_accounts.create!(name: "Hidden Sub", account_calendar_visible: false, account_calendar_subscription_type: "auto")

teacher, teacher_p = make_user(root, "Teacher One")
s1, s1_p = make_user(root, "Student One")
s2, s2_p = make_user(root, "Émile Zola")
s3, s3_p = make_user(root, "adam Ant")
obs, obs_p = make_user(root, "Observer Two")
outsider, outsider_p = make_user(root, "Outsider")
c1 = Course.create!(name: "Math K", course_code: "MK", account: sub, workflow_state: "available")
c2 = Course.create!(name: "Read K", course_code: "RK", account: sub2, workflow_state: "available")
c1.enroll_teacher(teacher, enrollment_state: "active")
[s1, s2, s3].each { |s| c1.enroll_student(s, enrollment_state: "active") }
c2.enroll_student(s1, enrollment_state: "active")
[s2, s3, s1].each { |s| c1.enroll_user(obs, "ObserverEnrollment", enrollment_state: "active", associated_user_id: s.id, allow_multiple_enrollments: true) }
s1.set_preference(:selected_calendar_contexts, ["course_#{c1.id}", 5, nil])
s1.set_preference(:enabled_account_calendars, [sub2.id, sub3.id.to_s])
s2.set_preference(:enabled_account_calendars, [sub2.id])
[s1, s2, s3, obs, teacher].each { |u| u.update_account_associations }
ev = c1.calendar_events.create!(title: "Zebra day", start_at: 2.days.from_now, end_at: 2.days.from_now + 1.hour)
c1.calendar_events.create!(title: "apple day", start_at: ev.start_at, end_at: ev.end_at)
c1.calendar_events.create!(title: "Äpfel day", start_at: ev.start_at, end_at: ev.end_at)
c1.assignments.create!(title: "Big essay", due_at: ev.start_at, workflow_state: "published", submission_types: "online_text_entry")
c1.assignments.create!(title: "big essay", due_at: ev.start_at, workflow_state: "published", submission_types: "online_text_entry")

puts({
  root: root.id, c1_feed: c1.feed_code, s1_feed: s1.feed_code, sub: sub.id, sub2: sub2.id, c1: c1.id, c2: c2.id,
  teacher_p: teacher_p.id, s1_p: s1_p.id, s2_p: s2_p.id, s3_p: s3_p.id, obs_p: obs_p.id, outsider_p: outsider_p.id
}.to_json)
