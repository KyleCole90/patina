# frozen_string_literal: true
# Gate 1 fixtures for AcceptEnrollmentInvitation of student enrollments: per
# server, an invited student in a published course with no assignments, and an
# invited teacher for comparison, each its own user.
require "json"
root = Account.default
out = {}
%w[rails rust].each do |side|
  c = Course.create!(name: "Invites", account: root, workflow_state: "available")
  rows = {}
  { "student" => "StudentEnrollment", "student2" => "StudentEnrollment", "teacher" => "TeacherEnrollment" }.each do |k, type|
    u = User.create!(name: "Inv #{k}")
    u.pseudonyms.create!(unique_id: "inv#{rand(10**9)}@example.com", account: root)
    e = c.enroll_user(u, type, enrollment_state: "invited")
    User.where(id: u.id).update_all(updated_at: Time.utc(2001, 1, 1))
    rows[k] = { enrollment: e.id, uuid: e.uuid, pseudonym: u.pseudonyms.first.id, user: u.id }
  end
  out[side] = { course: c.id, rows:, since: Time.now.utc.iso8601(6) }
end
puts JSON.generate(out)
