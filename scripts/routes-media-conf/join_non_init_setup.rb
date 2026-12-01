# frozen_string_literal: true
# Fixture for non-initiator & other-initiator conference join (w16 routes-media-conf).
require "json"
tag = SecureRandom.hex(4)
PluginSetting.where(name: %w[big_blue_button big_blue_button_fallback]).delete_all
PluginSetting.create!(name: "big_blue_button", settings: {
  domain: ENV.fetch("BBB_DOMAIN", "bbb.blah.com"), secret: "mock-secret", recording_enabled: true
})
out = {}
%w[a b].each do |k|
  c = Course.create!(name: "RMC join #{k}", course_code: "RMCJ-#{k}", account: Account.default)
  c.offer!
  t1 = User.create!(name: "RMC join teacher1 #{k}")
  t1.pseudonyms.create!(unique_id: "rmcjt1#{k}_#{tag}@example.com", account: Account.default)
  t1.communication_channels.create!(path: "rmcjt1#{k}_#{tag}@example.com", path_type: "email").confirm!
  c.enroll_teacher(t1, enrollment_state: "active")

  t2 = User.create!(name: "RMC join teacher2 #{k}")
  t2.pseudonyms.create!(unique_id: "rmcjt2#{k}_#{tag}@example.com", account: Account.default)
  t2.communication_channels.create!(path: "rmcjt2#{k}_#{tag}@example.com", path_type: "email").confirm!
  c.enroll_teacher(t2, enrollment_state: "active")

  s = User.create!(name: "RMC join student #{k}")
  s.pseudonyms.create!(unique_id: "rmcjs#{k}_#{tag}@example.com", account: Account.default)
  c.enroll_student(s, enrollment_state: "active")

  outsider = User.create!(name: "RMC join outsider #{k}")
  outsider.pseudonyms.create!(unique_id: "rmcjo#{k}_#{tag}@example.com", account: Account.default)

  # 1. Started conference with key + passwords (for non-initiator join)
  running = c.web_conferences.create!(
    title: "Running conf", conference_type: "BigBlueButton", duration: 60, user: t1,
    conference_key: "instructure_web_conference_rmc_#{k}_#{tag}",
    settings: { user_key: "u1234567", admin_key: "a1234567", create_time: "1700000000", domain: ENV.fetch("BBB_DOMAIN", "bbb.blah.com"), record: false }
  )
  running.add_initiator(t1)
  running.add_invitee(s)

  # 2. Long-running conference with start_at set (for :resume without isMeetingRunning)
  long_run = c.web_conferences.create!(
    title: "Long running conf", conference_type: "BigBlueButton", duration: nil, user: t1,
    start_at: Time.utc(2026, 11, 25, 11, 0, 0), started_at: Time.utc(2026, 11, 25, 11, 0, 0),
    conference_key: "instructure_web_conference_lr_#{k}_#{tag}",
    settings: { user_key: "u7654321", admin_key: "a7654321", create_time: "1700000001", domain: ENV.fetch("BBB_DOMAIN", "bbb.blah.com"), record: false }
  )
  long_run.add_initiator(t1)
  long_run.add_invitee(s)

  # 3. Fresh conference for teacher2 (!author initiator)
  fresh = c.web_conferences.create!(title: "Fresh conf", conference_type: "BigBlueButton", duration: 60, user: t1)
  fresh.add_initiator(t1)
  fresh.add_invitee(t2)

  out["course_#{k}"] = c.id
  out["t1_#{k}"] = t1.id; out["t1_#{k}_p"] = t1.pseudonyms.first.id
  out["t2_#{k}"] = t2.id; out["t2_#{k}_p"] = t2.pseudonyms.first.id
  out["s_#{k}"] = s.id; out["s_#{k}_p"] = s.pseudonyms.first.id
  out["outsider_#{k}"] = outsider.id; out["outsider_#{k}_p"] = outsider.pseudonyms.first.id
  out["running_#{k}"] = running.id
  out["long_run_#{k}"] = long_run.id
  out["fresh_#{k}"] = fresh.id
end
puts out.to_json
