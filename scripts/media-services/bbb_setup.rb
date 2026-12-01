# frozen_string_literal: true
# Fixture for the BigBlueButton API calls on the conferences page and on
# create (w16 media-services): big_blue_button_conference_spec's plugin
# (bbb.blah.com, a real host that answers 403) and conferences.
require "json"
tag = SecureRandom.hex(4)
PluginSetting.where(name: "big_blue_button").delete_all
PluginSetting.create!(name: "big_blue_button", settings: { domain: "bbb.blah.com", secret: "mock-secret", recording_enabled: true })
out = {}
%w[a b].each do |k|
  c = Course.create!(name: "MS16 bbb #{k}", account: Account.default)
  c.offer!
  t = User.create!(name: "MS16 bbb teacher #{k}")
  t.pseudonyms.create!(unique_id: "ms16bbb#{k}_#{tag}@example.com", account: Account.default)
  c.enroll_teacher(t, enrollment_state: "active")
  s = User.create!(name: "MS16 bbb student #{k}")
  s.pseudonyms.create!(unique_id: "ms16bbbs#{k}_#{tag}@example.com", account: Account.default)
  c.enroll_student(s, enrollment_state: "active")
  # recorded, with a key: preload_recordings asks for it
  BigBlueButtonConference.create!(conference_key: "instructure_web_conference_#{k}key", title: "Recorded", user: t,
                                  context: c, duration: 60, conference_type: "BigBlueButton", settings: { record: true })
  # started and long-running: finished? and resume ask isMeetingRunning
  lr = BigBlueButtonConference.create!(conference_key: "instructure_lr_#{k}", title: "Long running", user: t, context: c,
                                       duration: nil, conference_type: "BigBlueButton", settings: { record: false })
  lr.update_columns(started_at: 1.hour.ago)
  lr.add_initiator(t)
  out["teacher_#{k}_p"] = t.pseudonyms.first.id
  out["student_#{k}_p"] = s.pseudonyms.first.id
  out["course_#{k}"] = c.id
end
puts out.to_json
