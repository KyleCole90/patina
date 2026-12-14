# frozen_string_literal: true

# Gate 1 seed for wave 25 calendar-groups: the calendar-w24 seed plus
# conferences (BBB plugin, course/group/other-course conferences, a
# conference_selection tool) for the calendar conference sets (W25CG_SET).
require "json"
require "stringio"
set = ENV["W25CG_SET"].to_s
ENV["CALENDAR_W24_SET"] = ""
out = StringIO.new
orig = $stdout
$stdout = out
begin
  load "/usr/src/app/rust/scripts/calendar-w24/seed.rb"
ensure
  $stdout = orig
end
s = JSON.parse(out.string.lines.grep(/\A\{/).last)
root = Account.find(s["root"])
c1 = Course.find(s["c1"])
c2 = Course.find(s["c2"])
g1 = Group.find(s["g1"])
teacher = User.find(s["teacher"])
s1 = User.find(s["s1"])
Notification.create!(name: "Web Conference Invitation", category: "TestImmediately")
PluginSetting.where(name: %w[big_blue_button wimba]).delete_all
PluginSetting.create!(name: "big_blue_button", settings: { domain: "bbb.example.com", secret: "s3cret", recording_enabled: true })
if set.include?("wimba")
  PluginSetting.create!(name: "wimba", settings: { domain: "wimba.example.com", user: "wuser", password: "wpass" })
end
mk = lambda do |ctx, title, user = teacher|
  c = BigBlueButtonConference.create!(title:, user:, context: ctx, conference_type: "BigBlueButton", settings: { record: false })
  c.add_initiator(user)
  c
end
c1_conf = mk.call(c1, "C1 conf")
c2_conf = mk.call(c2, "C2 conf")
g1_conf = mk.call(g1, "G1 conf", s1)
ev_conf = mk.call(c1, "Event conf")
c1_ev = c1.calendar_events.create!(title: "With conf", start_at: Time.utc(2026, 12, 20, 10), end_at: Time.utc(2026, 12, 20, 11), web_conference: ev_conf)
g1_ev = g1.calendar_events.create!(title: "Group ev", start_at: Time.utc(2026, 12, 21, 10), end_at: Time.utc(2026, 12, 21, 11))
lti = LtiConference.new(title: "Lti conf", user: teacher, context: c1)
tool = c1.context_external_tools.create!(name: "Conf Tool", consumer_key: "k", shared_secret: "s", url: "http://tool.example.com/launch",
                                         settings: { conference_selection: { url: "http://tool.example.com/conf", message_type: "LtiResourceLinkRequest" } })
tool2 = root.context_external_tools.create!(name: "Account Conf Tool", consumer_key: "k", shared_secret: "s", url: "http://tool2.example.com/launch",
                                            settings: { conference_selection: { url: "http://tool2.example.com/conf" } })
lti.conference_type = "LtiConference"
lti.lti_settings = { tool_id: tool.id }.with_indifferent_access
lti.save!
lti.add_initiator(teacher)
if set.include?("lti")
  Account.site_admin.enable_feature!(:conference_selection_lti_placement)
end
if set.include?("icu")
  # groups#index sorts names with the viewer's locale (tailored collation)
  gc = c1.group_categories.create!(name: "ICU set")
  ["Zeta", "Älg", "Ångest", "ab 10", "ab 9", "Øre", "ch", "cz", "hz"].each do |n|
    gc.groups.create!(name: n, context: c1).add_user(s1, "accepted")
  end
  s1.update!(locale: set[/icu_(\w+)/, 1] || "sv")
end
s.merge!(c1_conf: c1_conf.id, c2_conf: c2_conf.id, g1_conf: g1_conf.id, ev_conf: ev_conf.id, c1_ev: c1_ev.id, g1_ev: g1_ev.id,
         lti_conf: lti.id, tool: tool.id, tool2: tool2.id)
puts s.to_json
