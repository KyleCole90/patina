# frozen_string_literal: true
# Setup for Batch 2 unregistered Conferences routes Gate 1 parity (slot 4).
require "json"

account = Account.default
bbb_domain = ENV["BBB_DOMAIN"] || "bbb.blah.com"
bbb_secret = "rmc_test_secret_123"
PluginSetting.find_or_initialize_by(name: "big_blue_button").update!(
  disabled: false,
  settings: { domain: bbb_domain, secret: bbb_secret, recording_enabled: true }
)

def make_user(name, prefix)
  u = User.create!(name: name)
  p = u.pseudonyms.create!(
    unique_id: "#{prefix}_#{SecureRandom.hex(4)}@example.com",
    password: "password123", password_confirmation: "password123",
    account: Account.default
  )
  [u, p]
end

out = { "bbb_secret" => bbb_secret }
%w[a b].each do |side|
  c = Course.create!(name: "RMC ConfRoutes #{side}", course_code: "RMCCF-#{side}", account: account, workflow_state: "available")
  t, tp = make_user("RMC CF teacher #{side}", "rmccft#{side}")
  st, stp = make_user("RMC CF student #{side}", "rmccfs#{side}")
  out_u, out_p = make_user("RMC CF outsider #{side}", "rmccfo#{side}")
  c.enroll_teacher(t, enrollment_state: "active")
  c.enroll_student(st, enrollment_state: "active")
  g = c.groups.create!(name: "RMC CF group #{side}", account: account)
  g.add_user(t)
  g.add_user(st)

  # Course conferences: one active (for join/close/recording/settings/update), one for delete
  cc_main = c.web_conferences.create!(
    title: "CF Course Main #{side}", conference_type: "BigBlueButton", user: t, duration: 60,
    conference_key: "rmc_cmain_#{side}_#{SecureRandom.hex(3)}",
    started_at: Time.zone.parse("2026-11-25T11:30:00Z"),
    start_at: Time.zone.parse("2026-11-25T11:30:00Z"),
    end_at: Time.zone.parse("2026-11-25T12:30:00Z"),
    settings: { user_key: "uk123456", admin_key: "ak123456", record: true, domain: bbb_domain }
  )
  cc_main.add_initiator(t)
  cc_main.add_invitee(st)

  cc_del = c.web_conferences.create!(
    title: "CF Course Del #{side}", conference_type: "BigBlueButton", user: t, duration: 60,
    conference_key: "rmc_cdel_#{side}_#{SecureRandom.hex(3)}",
    settings: { user_key: "uk123456", admin_key: "ak123456", record: false, domain: bbb_domain }
  )
  cc_del.add_initiator(t)

  # Group conferences: one active (for join/close/recording/recording_ready/settings/update), one for delete
  gc_main = g.web_conferences.create!(
    title: "CF Group Main #{side}", conference_type: "BigBlueButton", user: t, duration: 60,
    conference_key: "rmc_gmain_#{side}_#{SecureRandom.hex(3)}",
    started_at: Time.zone.parse("2026-11-25T11:30:00Z"),
    start_at: Time.zone.parse("2026-11-25T11:30:00Z"),
    end_at: Time.zone.parse("2026-11-25T12:30:00Z"),
    settings: { user_key: "uk123456", admin_key: "ak123456", record: true, domain: bbb_domain }
  )
  gc_main.add_initiator(t)
  gc_main.add_invitee(st)

  gc_del = g.web_conferences.create!(
    title: "CF Group Del #{side}", conference_type: "BigBlueButton", user: t, duration: 60,
    conference_key: "rmc_gdel_#{side}_#{SecureRandom.hex(3)}",
    settings: { user_key: "uk123456", admin_key: "ak123456", record: false, domain: bbb_domain }
  )
  gc_del.add_initiator(t)

  # Pre-sign valid JWT for gc_main recording_ready
  jwt_ok = Canvas::Security.create_jwt({ meeting_id: gc_main.conference_key }, 1.hour.from_now, bbb_secret)
  jwt_wrong_id = Canvas::Security.create_jwt({ meeting_id: "wrong_meeting" }, 1.hour.from_now, bbb_secret)

  out["course_#{side}"] = c.id
  out["group_#{side}"] = g.id
  out["teacher_#{side}"] = t.id
  out["teacher_#{side}_p"] = tp.id
  out["student_#{side}"] = st.id
  out["student_#{side}_p"] = stp.id
  out["outsider_#{side}"] = out_u.id
  out["outsider_#{side}_p"] = out_p.id
  out["cc_main_#{side}"] = cc_main.id
  out["cc_del_#{side}"] = cc_del.id
  out["gc_main_#{side}"] = gc_main.id
  out["gc_del_#{side}"] = gc_del.id
  out["jwt_ok_#{side}"] = jwt_ok
  out["jwt_wrong_#{side}"] = jwt_wrong_id
end

puts JSON.generate(out)
