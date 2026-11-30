# frozen_string_literal: true
# Gate 1 fixtures for accepting and rejecting enrollment invitations: per
# server, invited teacher/TA/designer enrollments in a published course, one
# in a section that has ended (not invited by date), each for its own user.
require "json"
root = Account.default
out = {}
%w[rails rust].each do |side|
  c = Course.create!(name: "Invites", account: root, workflow_state: "available")
  ended = c.course_sections.create!(name: "Ended", start_at: 20.days.ago, end_at: 10.days.ago, restrict_enrollments_to_section_dates: true)
  rows = {}
  { "teacher" => ["TeacherEnrollment", nil], "ta" => ["TaEnrollment", nil], "designer" => ["DesignerEnrollment", nil],
    "ended" => ["TaEnrollment", ended], "rest_teacher" => ["TeacherEnrollment", nil], "rest_ta" => ["TaEnrollment", nil] }.each do |k, (type, sec)|
    u = User.create!(name: "Inv #{k}")
    u.pseudonyms.create!(unique_id: "inv#{rand(10**9)}@example.com", account: root)
    e = c.enroll_user(u, type, enrollment_state: "invited", section: sec)
    User.where(id: u.id).update_all(updated_at: Time.utc(2001, 1, 1))
    rows[k] = { enrollment: e.id, uuid: e.uuid, pseudonym: u.pseudonyms.first.id, user: u.id }
  end
  out[side] = { course: c.id, rows: }
end
puts JSON.generate(out)
