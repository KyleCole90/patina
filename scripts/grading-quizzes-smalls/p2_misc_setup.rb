# Seeds canvas_test_$SLOT for pass 2: SIS course lookups, odd ids, a course
# with locale "is", masquerading admins, observer missing submissions.
require "json"
root = Account.default
tag = SecureRandom.hex(4)
mk = lambda do |name|
  u = User.create!(name:)
  [u, root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}").id]
end
admin, ap = mk.("P2 Admin")
root.account_users.create!(user: admin)
t, tp = mk.("P2 Teacher")
s, sp = mk.("P2 Student")
o, op = mk.("P2 Observer")
c = root.courses.create!(name: "P2 #{tag}", workflow_state: "available", sis_source_id: "P2-SIS.#{tag}", integration_id: "P2-INT-#{tag}")
c.enroll_teacher(t, enrollment_state: "active")
c.enroll_student(s, enrollment_state: "active")
oe = c.enroll_user(o, "ObserverEnrollment", enrollment_state: "active")
oe.update!(associated_user_id: s.id)
c.course_sections.create!(name: "Sec B")
is = root.courses.create!(name: "P2 is #{tag}", workflow_state: "available", locale: "is")
is.enroll_teacher(t, enrollment_state: "active")
is.enroll_student(s, enrollment_state: "active")
a = is.assignments.create!(title: "Verkefni", points_possible: 5, due_at: Time.zone.parse("2030-05-05 10:00"), workflow_state: "published")
ov = a.assignment_overrides.create!(set_type: "ADHOC", due_at: Time.zone.parse("2030-06-06 10:00"), due_at_overridden: true)
ov.assignment_override_students.create!(user: s)
m = is.context_modules.create!(name: "Eining")
tag1 = m.add_item(type: "assignment", id: a.id)
other = Account.create!(name: "P2 other root #{tag}")
c2 = other.courses.create!(name: "P2 other", sis_source_id: "P2-SIS.#{tag}")
puts({ root: root.id, c: c.id, c_uuid: c.uuid, c_lti: c.lti_context_id || "", is: is.id, a: a.id, tag: tag1.id, sis: "P2-SIS.#{tag}", int: "P2-INT-#{tag}",
       s_id: s.id, o_id: o.id, admin: ap, t: tp, s: sp, o: op }.to_json)
