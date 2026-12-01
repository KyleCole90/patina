# frozen_string_literal: true
# Fixture for ConferencesController#join (w16 media-tail): twins a (Rails) and b (Rust),
# each with a fresh BigBlueButton conference, an ended one, and an invited student.
# BBB_DOMAIN picks the plugin's host: bbb.blah.com answers 403, a fake answers SUCCESS.
require "json"
tag = SecureRandom.hex(4)
domain = ENV.fetch("BBB_DOMAIN", "bbb.blah.com")
PluginSetting.where(name: %w[big_blue_button big_blue_button_fallback]).delete_all
PluginSetting.create!(name: "big_blue_button", settings: { domain:, secret: "mock-secret", recording_enabled: true })
out = { "domain" => domain }
%w[a b].each do |k|
  c = Course.create!(name: "MT16 join #{k}", course_code: "MT16-#{k}", account: Account.default)
  c.offer!
  t = User.create!(name: "MT16 join teacher #{k}")
  t.pseudonyms.create!(unique_id: "mt16join#{k}_#{tag}@example.com", account: Account.default)
  t.communication_channels.create!(path: "mt16join#{k}_#{tag}@example.com", path_type: "email").confirm!
  c.enroll_teacher(t, enrollment_state: "active")
  s = User.create!(name: "MT16 join student #{k}")
  s.pseudonyms.create!(unique_id: "mt16joins#{k}_#{tag}@example.com", account: Account.default)
  c.enroll_student(s, enrollment_state: "active")
  base = "http://127.0.0.1:3000/courses/#{c.id}"
  us = { "record" => "1", "share_webcam" => "1", "share_microphone" => "0", "send_public_chat" => "1",
         "send_private_chat" => "1", "enable_waiting_room" => "0", "share_other_webcams" => "1" }
  mk = lambda do |title|
    conf = c.web_conferences.build(title:, duration: 60, conference_type: "BigBlueButton", user: t)
    conf.settings[:default_return_url] = base
    conf.user_settings = us
    conf.save!
    conf.add_initiator(t)
    conf.add_invitee(s)
    conf.save!
    conf
  end
  fresh = mk.call("Fresh")
  ended = mk.call("Ended")
  ended.update_columns(started_at: 3.hours.ago, start_at: 3.hours.ago, end_at: 2.hours.ago, ended_at: 2.hours.ago)
  out["teacher_#{k}_p"] = t.pseudonyms.first.id
  out["student_#{k}_p"] = s.pseudonyms.first.id
  out["course_#{k}"] = c.id
  out["fresh_#{k}"] = fresh.id
  out["ended_#{k}"] = ended.id
  out["teacher_#{k}"] = t.id
end
puts out.to_json
