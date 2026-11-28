# frozen_string_literal: true
# Fixture for the shared 401/404 pages on ai_experiences and group files (wave 12).
require "json"
off = Course.create!(name: "UX Off")
off.offer!
off.disable_feature!(:ai_experiences)
on = Course.create!(name: "UX On")
on.offer!
on.enable_feature!(:ai_experiences)
mk = lambda do |name|
  u = User.create!(name:)
  [u, u.pseudonyms.create!(unique_id: "ux_#{SecureRandom.hex(4)}@example.com", account: Account.default)]
end
t, tp = mk.call("UX Teacher")
st, sp = mk.call("UX Student")
off.enroll_teacher(t, enrollment_state: "active")
on.enroll_teacher(t, enrollment_state: "active")
on.enroll_student(st, enrollment_state: "active")
exp = on.ai_experiences.create!(title: "UX exp", learning_objective: "x", pedagogical_guidance: "y")
member, mp = mk.call("UX Member")
on.enroll_student(member, enrollment_state: "active")
g = on.groups.create!(name: "UX Group")
g.add_user(member)
pages = [["flag off index 404", "/courses/#{off.id}/ai_experiences", "teacher", 404],
         ["flag off new 404", "/courses/#{off.id}/ai_experiences/new", "teacher", 404],
         ["student new 401", "/courses/#{on.id}/ai_experiences/new", "student", 401],
         ["student edit 401", "/courses/#{on.id}/ai_experiences/#{exp.id}/edit", "student", 401],
         ["teacher index 200", "/courses/#{on.id}/ai_experiences", "teacher", 200],
         ["non-member group files 401", "/groups/#{g.id}/files", "student", 401],
         ["member group files 200", "/groups/#{g.id}/files", "member", 200]]
puts({ teacher_p: tp.id, student_p: sp.id, member_p: mp.id, pages: }.to_json)
