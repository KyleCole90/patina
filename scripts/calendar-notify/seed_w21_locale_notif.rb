# frozen_string_literal: true

# Gate 1 seed for wave 21 Batch 2: locale assignment emails (course locale,
# sub-account default_locale, user locale, daily/weekly summaries, dashboard),
# announcement broadcasts (section-specific, observers, created-by-you,
# comments disabled, concluded course, teacher/student roles, markup),
# and discussion entry broadcasts (anonymous, author email, long name, graded).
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

fr_acct = Account.create!(name: "French Dept", parent_account: root, root_account: root, default_locale: "fr")
email_acct = Account.create!(name: "Author Email Dept", parent_account: root, root_account: root,
                             settings: { author_email_in_notifications: true })

def make_user(acct, name, locale: nil, tz: nil)
  u = User.create!(name:, short_name: name, workflow_state: "registered", locale:, time_zone: tz)
  p = u.pseudonyms.create!(account: acct, unique_id: "#{name.downcase.gsub(/[^a-z0-9]+/, ".")}@example.com",
                           password: "password123", password_confirmation: "password123")
  cc = u.communication_channels.create!(path: "#{name.downcase.gsub(/[^a-z0-9]+/, ".")}@example.com")
  cc.confirm!
  u.preferences
  u.save!
  [u, p, cc]
end

teacher, teacher_p, teacher_cc = make_user(root, "Teacher One")
long_author, long_author_p, _ = make_user(root, "Professor Maximilian Alexander Bartholomew Richardson the Third")
s_en, s_en_p, s_en_cc = make_user(root, "Student English")
s_es, s_es_p, s_es_cc = make_user(root, "Student Spanish", locale: "es")
s_sum, s_sum_p, s_sum_cc = make_user(root, "Student Summary", locale: "es")
obs, obs_p, _ = make_user(root, "Observer One")
outsider, outsider_p, _ = make_user(root, "Outsider")

# 1. Spanish course
c_es = Course.create!(name: "Biologia", course_code: "BIO-ES", account: root, workflow_state: "available", locale: "es")
c_es.enroll_teacher(teacher, enrollment_state: "active")
c_es.enroll_student(s_en, enrollment_state: "active")
c_es.enroll_student(s_sum, enrollment_state: "active")

# 2. Course inheriting French sub-account default_locale
c_fr = Course.create!(name: "Chimie", course_code: "CHM-FR", account: fr_acct, workflow_state: "available")
c_fr.enroll_teacher(teacher, enrollment_state: "active")
c_fr.enroll_student(s_en, enrollment_state: "active")

# 3. English course with mixed user locales + sections + observer
c_mix = Course.create!(name: "Physics", course_code: "PHY", account: root, workflow_state: "available")
sec1 = c_mix.course_sections.create!(name: "Sec One")
sec2 = c_mix.course_sections.create!(name: "Sec Two")
c_mix.enroll_teacher(teacher, enrollment_state: "active")
c_mix.enroll_teacher(long_author, enrollment_state: "active")
c_mix.enroll_student(s_en, section: sec1, enrollment_state: "active")
c_mix.enroll_student(s_es, section: sec2, enrollment_state: "active")
c_mix.enroll_user(obs, "ObserverEnrollment", enrollment_state: "active", associated_user_id: s_en.id)

# 4. Course with lock_all_announcements
c_locked = Course.create!(name: "Locked Ann", course_code: "LCK", account: root, workflow_state: "available",
                          settings: { lock_all_announcements: true })
c_locked.enroll_teacher(teacher, enrollment_state: "active")
c_locked.enroll_student(s_en, enrollment_state: "active")

# 5. Course under email_acct (author_email_in_notifications: true)
c_email = Course.create!(name: "Email Course", course_code: "EML", account: email_acct, workflow_state: "available")
c_email.enroll_teacher(teacher, enrollment_state: "active")
c_email.enroll_student(s_en, enrollment_state: "active")

# 6. Clean English course for announcement created-by-you + rich HTML + plain text
c_ann = Course.create!(name: "History", course_code: "HIS", account: root, workflow_state: "available")
c_ann.enroll_teacher(teacher, enrollment_state: "active")
c_ann.enroll_student(s_en, enrollment_state: "active")

notifs = {}
[
  ["Assignment Created", "Due Date"],
  ["Assignment Changed", "Course Content"],
  ["Assignment Due Date Changed", "Due Date"],
  ["New Announcement", "Announcement"],
  ["Announcement Created By You", "Announcement Created By You"],
  ["New Discussion Entry", "Discussion"],
  ["Announcement Reply", "Announcement Reply"],
  ["New Discussion Topic", "Discussion"],
].each do |name, cat|
  notifs[name] = Notification.create!(name:, category: cat)
end

# Give immediate policies so messages actually render
[teacher_cc, s_en_cc, s_es_cc].each do |cc|
  notifs.each_value do |n|
    NotificationPolicy.create!(notification: n, communication_channel: cc, frequency: "immediately")
  end
end
NotificationPolicy.create!(notification: notifs["Assignment Created"], communication_channel: s_sum_cc, frequency: "daily")
NotificationPolicy.create!(notification: notifs["Assignment Due Date Changed"], communication_channel: s_sum_cc, frequency: "weekly")

a_es = c_es.assignments.create!(title: "Tarea Uno", workflow_state: "published", due_at: Time.utc(2026, 12, 20, 17), points_possible: 10)
a_fr = c_fr.assignments.create!(title: "Devoir Un", workflow_state: "published", due_at: Time.utc(2026, 12, 20, 17), points_possible: 10)
a_mix = c_mix.assignments.create!(title: "Lab One", workflow_state: "published", due_at: Time.utc(2026, 12, 20, 17), points_possible: 10)

# Topics for discussion entry tests
t_plain = c_mix.discussion_topics.create!(title: "General Talk", message: "<p>Hello</p>", user: teacher, workflow_state: "active")
t_plain.subscribe(s_en)
t_anon = c_mix.discussion_topics.create!(title: "Anon Talk", message: "<p>Anon</p>", user: teacher, workflow_state: "active", anonymous_state: "full_anonymity")
t_anon.subscribe(teacher)
t_anon.subscribe(s_en)
t_graded = c_mix.discussion_topics.create!(title: "Graded Talk", message: "<p>Graded</p>", user: teacher, workflow_state: "active",
                                           assignment: c_mix.assignments.create!(title: "Graded Talk", submission_types: "discussion_topic", workflow_state: "published", points_possible: 5))
t_graded.subscribe(s_en)
t_email = c_email.discussion_topics.create!(title: "Email Talk", message: "<p>Hi</p>", user: teacher, workflow_state: "active")
t_email.subscribe(s_en)

[a_es, a_fr, a_mix, t_plain, t_anon, t_graded, t_email].each do |r|
  r.update_columns(created_at: 2.days.ago, updated_at: 2.days.ago)
end
Message.delete_all
DelayedMessage.delete_all
StreamItem.delete_all

puts({
  root: root.id, c_es: c_es.id, c_fr: c_fr.id, c_mix: c_mix.id, c_locked: c_locked.id, c_email: c_email.id, c_ann: c_ann.id,
  sec1: sec1.id, sec2: sec2.id,
  a_es: a_es.id, a_fr: a_fr.id, a_mix: a_mix.id,
  t_plain: t_plain.id, t_anon: t_anon.id, t_graded: t_graded.id, t_email: t_email.id,
  teacher_p: teacher_p.id, long_author_p: long_author_p.id, s_en_p: s_en_p.id, s_es_p: s_es_p.id,
  obs_p: obs_p.id, outsider_p: outsider_p.id
}.to_json)
