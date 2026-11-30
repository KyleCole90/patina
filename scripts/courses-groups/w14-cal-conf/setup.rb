# frozen_string_literal: true
# Gate 1 fixtures for calendars#show with the BigBlueButton plugin on:
# a teacher of a course with a group, a student, and an account admin.
# ARGV[0] "recording" turns on BBB recording; "off" removes the plugin
# setting this gate made.
require "json"
if ARGV[0] == "off"
  PluginSetting.where(name: "big_blue_button").destroy_all
  puts JSON.generate(ok: true)
  exit
end
ps = PluginSetting.find_or_initialize_by(name: "big_blue_button")
ps.disabled = false
ps.settings = { domain: "bbb.example.com", secret: "secret", recording_enabled: ARGV[0] == "recording" }
ps.save!
root = Account.default
mk = ->(n) { u = User.create!(name: n); u.pseudonyms.create!(unique_id: "cc#{rand(10**9)}@example.com", account: root); u }
c = Course.create!(name: "Cal Conf", account: root, workflow_state: "available")
t = mk.("CC Teacher"); s = mk.("CC Student"); a = mk.("CC Admin")
c.enroll_teacher(t, enrollment_state: "active"); c.enroll_student(s, enrollment_state: "active")
g = c.groups.create!(name: "CC Group")
g.add_user(s)
root.account_users.create!(user: a)
puts JSON.generate(course: c.id, teacher: t.pseudonyms.first.id, student: s.pseudonyms.first.id, admin: a.pseudonyms.first.id)
