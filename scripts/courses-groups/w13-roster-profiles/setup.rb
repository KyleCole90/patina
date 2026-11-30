# frozen_string_literal: true
# Gate 1 fixtures for context#roster_user with profiles on (no avatars).
require "json"
root = Account.default
root.settings[:enable_profiles] = true
if ARGV[0] == "avatars"
  root.enable_service(:avatars)
  root.settings[:avatars] = "enabled_pending"
else
  root.disable_service(:avatars)
end
root.save!
mk = ->(n) { u = User.create!(name: n); u.pseudonyms.create!(unique_id: "#{n.parameterize}#{rand(10**8)}@example.com", account: root); u }
t = mk.("RP Teacher"); ta = mk.("RP TA"); s = mk.("RP Student"); s2 = mk.("RP Classmate"); obs = mk.("RP Observer")
c = Course.create!(name: "RP Course", account: root); c.offer!
c.enroll_teacher(t, enrollment_state: "active")
c.enroll_ta(ta, enrollment_state: "active")
c.enroll_student(s, enrollment_state: "active")
done = c.enroll_student(s2, enrollment_state: "active")
done.conclude
c.enroll_user(obs, "ObserverEnrollment", enrollment_state: "active", associated_user_id: s.id)
s.profile.update!(bio: "Hello there", title: "Learner")
s.update!(avatar_state: "submitted")
c.enroll_student(s3 = mk.("RP Peer"), enrollment_state: "active")
puts JSON.generate(course: c.id, teacher: t.pseudonyms.first.id, ta: ta.pseudonyms.first.id, student: s.pseudonyms.first.id,
                   student_id: s.id, classmate_id: s2.id, ta_id: ta.id, teacher_id: t.id, observer_id: obs.id, peer: s3.pseudonyms.first.id)
