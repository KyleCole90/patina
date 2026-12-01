# frozen_string_literal: true
# Fixture for closing a long-running Wimba conference (w16 media-tail): dashboard_spec's
# "ends conferences from stream". Twins a (Rails) and b (Rust).
require "json"
tag = SecureRandom.hex(4)
PluginSetting.where(name: %w[big_blue_button big_blue_button_fallback]).delete_all
PluginSetting.find_or_create_by!(name: "wimba") { |ps| ps.settings = { domain: "wimba.test" } }
out = {}
%w[a b].each do |k|
  c = Course.create!(name: "MT16 wimba #{k}", account: Account.default)
  c.offer!
  t = User.create!(name: "MT16 wimba teacher #{k}")
  t.pseudonyms.create!(unique_id: "mt16w#{k}_#{tag}@example.com", account: Account.default)
  c.enroll_teacher(t, enrollment_state: "active")
  conf = c.web_conferences.build({ title: "my Conference", conference_type: "Wimba", duration: nil })
  conf.user = t
  conf.save!
  conf.restart
  conf.add_initiator(t)
  conf.add_invitee(t)
  conf.save!
  out["teacher_#{k}_p"] = t.pseudonyms.first.id
  out["teacher_#{k}"] = t.id
  out["course_#{k}"] = c.id
  out["conf_#{k}"] = conf.id
end
puts out.to_json
