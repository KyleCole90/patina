# frozen_string_literal: true
# Fixture for conference create with calendar_event AND confirmed email channels so
# New Event Created actually generates messages (body + html_body) and delayed_jobs.
require "json"
tag = SecureRandom.hex(4)
PluginSetting.where(name: %w[big_blue_button wimba]).delete_all
PluginSetting.create!(name: "big_blue_button", settings: { domain: "bbb.blah.com", secret: "secret", recording_enabled: true })
notif = Notification.find_or_create_by!(name: "New Event Created") { |n| n.category = "Course Content" }
out = {}
%w[a b].each do |k|
  c = Course.create!(name: "MT16 cal #{k}", course_code: "MT16C-#{k}", account: Account.default)
  c.offer!
  t = User.create!(name: "cal teacher #{k}")
  t.register!
  t.pseudonyms.create!(unique_id: "mt16cal#{k}_#{tag}@example.com", account: Account.default)
  t.communication_channels.create!(path: "mt16cal#{k}_#{tag}@example.com", path_type: "email").confirm!
  c.enroll_teacher(t, enrollment_state: "active")
  (1..2).each do |i|
    s = User.create!(name: "cal student #{k}#{i}")
    s.register!
    s.pseudonyms.create!(unique_id: "mt16cals#{k}#{i}_#{tag}@example.com", account: Account.default)
    cc = s.communication_channels.create!(path: "mt16cals#{k}#{i}_#{tag}@example.com", path_type: "email")
    cc.confirm!
    NotificationPolicy.find_or_initialize_by(notification: notif, communication_channel: cc).update!(frequency: "immediately") if i == 1
    c.enroll_student(s, enrollment_state: "active")
  end
  out["course_#{k}"] = c.id
  out["teacher_#{k}"] = t.id
  out["teacher_#{k}_p"] = t.pseudonyms.first.id
end
puts out.to_json
