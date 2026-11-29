# frozen_string_literal: true
# Gate 1 fixtures for courses#show (feed home) with web conferences.
require "json"
root = Account.default
PluginSetting.find_or_create_by!(name: "wimba") { |p| p.settings = { "domain" => "wimba.instructure.com" } }
mk = ->(n) { u = User.create!(name: n); u.pseudonyms.create!(unique_id: "#{n.parameterize}#{rand(10**8)}@example.com", account: root); u }
c = Course.create!(name: "Conf Course", account: root, default_view: "feed")
c.offer!
t = mk.("Conf Teacher"); s = mk.("Conf Student"); other = mk.("Conf Other")
c.enroll_teacher(t, enrollment_state: "active")
[s, other].each { |u| c.enroll_student(u, enrollment_state: "active") }
live = c.web_conferences.build(title: "my Conference", conference_type: "Wimba", duration: 60)
live.user = t
live.save!
live.restart
live.add_initiator(t); live.add_invitee(s); live.add_attendee(s)
live.save!
long = c.web_conferences.build(title: "Long one", conference_type: "Wimba")
long.user = t
long.save!
long.restart
long.add_invitee(s)
long.save!
done = c.web_conferences.build(title: "Done", conference_type: "Wimba", duration: 30)
done.user = t
done.save!
done.restart
done.add_invitee(s)
done.update!(ended_at: 1.hour.ago)
idle = c.web_conferences.build(title: "Never started", conference_type: "Wimba", duration: 30)
idle.user = t
idle.save!
idle.add_invitee(s)
c2 = Course.create!(name: "Conf Done Course", account: root, default_view: "feed")
c2.offer!
c2.enroll_student(s, enrollment_state: "active")
d2 = c2.web_conferences.build(title: "Old", conference_type: "Wimba", duration: 30)
d2.user = s
d2.save!
puts JSON.generate(course: c.id, course2: c2.id, teacher: t.pseudonyms.first.id, student: s.pseudonyms.first.id, other: other.pseudonyms.first.id)
