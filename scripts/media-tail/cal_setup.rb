# frozen_string_literal: true
# Fixture for a conference created with its calendar event (w16 media-tail): twins a (Rails)
# and b (Rust), each a course with a teacher and two students. NOTIFY=1 also creates the
# "New Event Created" notification and email channels, so the event's broadcast is planned.
require "json"
tag = SecureRandom.hex(4)
PluginSetting.where(name: %w[big_blue_button big_blue_button_fallback]).delete_all
PluginSetting.create!(name: "big_blue_button", settings: { domain: "bbb.blah.com", secret: "mock-secret", recording_enabled: true })
# Rails caches notifications per process: keep the row across runs (restart the server
# after the first NOTIFY=1 run), and delete it without NOTIFY
notification = nil
if ENV["NOTIFY"] == "1"
  notification = Notification.find_or_create_by!(name: "New Event Created") { |n| n.category = "Calendar"; n.subject = "No Subject" }
else
  Notification.where(name: "New Event Created").delete_all
end
out = {}
%w[a b].each do |k|
  c = Course.create!(name: "MT16 cal #{k}", course_code: "MT16C-#{k}", account: Account.default)
  c.offer!
  t = User.create!(name: "MT16 cal teacher #{k}")
  t.pseudonyms.create!(unique_id: "mt16cal#{k}_#{tag}@example.com", account: Account.default)
  t.communication_channels.create!(path: "mt16cal#{k}_#{tag}@example.com", path_type: "email").confirm!
  c.enroll_teacher(t, enrollment_state: "active")
  2.times do |i|
    s = User.create!(name: "MT16 cal student #{k}#{i}")
    s.pseudonyms.create!(unique_id: "mt16cals#{k}#{i}_#{tag}@example.com", account: Account.default)
    cc = s.communication_channels.create!(path: "mt16cals#{k}#{i}_#{tag}@example.com", path_type: "email")
    cc.confirm!
    NotificationPolicy.find_or_create_by!(notification:, communication_channel: cc).update!(frequency: "immediately") if notification
    c.enroll_student(s, enrollment_state: "active")
  end
  out["teacher_#{k}_p"] = t.pseudonyms.first.id
  out["teacher_#{k}"] = t.id
  out["course_#{k}"] = c.id
end
puts out.to_json
