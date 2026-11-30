# frozen_string_literal: true
# Gate 1 fixtures for courses#show on a created (never claimed) course:
# twin courses, one per server.
require "json"
root = Account.default
mk = ->(n) { u = User.create!(name: n); u.pseudonyms.create!(unique_id: "#{n.parameterize}#{rand(10**8)}@example.com", account: root); u }
out = {}
%w[rails rust].each do |side|
  c = Course.create!(name: "Claim Me", account: root)
  t = mk.("Claim Teacher"); s = mk.("Claim Student")
  c.enroll_teacher(t, enrollment_state: "active"); c.enroll_student(s, enrollment_state: "active")
  Folder.root_folders(c) # Rails creates "course files" while rendering
  Enrollment.where(course_id: c.id).update_all(updated_at: Time.utc(2001, 1, 1))
  User.where(id: [t.id, s.id]).update_all(updated_at: Time.utc(2001, 1, 1))
  # enrolling the teacher claims the course: put it back to created
  c.update_column(:workflow_state, "created")
  out[side] = { course: c.id, teacher: t.pseudonyms.first.id, student: s.pseudonyms.first.id }
end
puts JSON.generate(out)
