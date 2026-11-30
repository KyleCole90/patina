# frozen_string_literal: true
# Setup for wave 14 registration: creation_pending users with a channel, as communication_channels_spec builds them
# AlertsController (account + course), and web AccountNotificationsController.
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
course = Course.create!(name: "Feed & <Course>", account: Account.default) { |c| c.workflow_state = "available" }
t = User.create!(name: "Teach") { |u| u.workflow_state = "registered" }
e = course.enroll_teacher(t, enrollment_state: "active")
s = User.create!(name: "Stud") { |u| u.workflow_state = "registered" }
se = course.enroll_student(s, enrollment_state: "active")
course.announcements.create!(title: "First <b>", message: "<p>hello &amp; bye</p>", user: t)
course.announcements.create!(title: "No author", message: "x")
course.announcements.create!(title: "Delayed", message: "later", delayed_post_at: 2.days.from_now, workflow_state: "post_delayed", user: t)
course.announcements.create!(title: "Locked", message: "gone", lock_at: 1.day.ago, user: t)
course.announcements.create!(title: "Unlocks later", message: "soon", unlock_at: 2.days.from_now, user: t)
gone = User.create!(name: "Gone") { |u| u.workflow_state = "registered" }
ge = course.enroll_student(gone, enrollment_state: "active")
ge.destroy
obs = User.create!(name: "Obs") { |u| u.workflow_state = "registered" }
oe = course.enroll_user(obs, "ObserverEnrollment", enrollment_state: "active")
c2 = Course.create!(name: "Unpub", account: Account.default)
ue = c2.enroll_student(s, enrollment_state: "active")
tp = t.pseudonyms.create!(unique_id: "teach@example.com", password: "asdfasdf1", password_confirmation: "asdfasdf1", account: Account.default)
puts({ e: e.uuid, se: se.uuid, ue: ue.uuid, ge: ge.uuid, oe: oe.uuid, tp: tp.id, course: course.id }.to_json)
