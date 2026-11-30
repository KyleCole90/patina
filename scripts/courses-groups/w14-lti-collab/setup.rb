# frozen_string_literal: true
# Gate 1 fixtures for GET /courses/:id/lti_collaborations when the course hid
# the tab (new_collaborations on): a hidden course and a visible one, each
# with a teacher and a student.
require "json"
root = Account.default
root.set_feature_flag!(:new_collaborations, "on")
mk = ->(n) { u = User.create!(name: n); u.pseudonyms.create!(unique_id: "lc#{rand(10**9)}@example.com", account: root); u }
out = {}
%w[hidden visible].each do |kind|
  c = Course.create!(name: "LTI Collab #{kind}", account: root, workflow_state: "available")
  t = mk.("LC Teacher"); s = mk.("LC Student")
  c.enroll_teacher(t, enrollment_state: "active"); c.enroll_student(s, enrollment_state: "active")
  if kind == "hidden"
    c.tab_configuration = [{ id: Course::TAB_COLLABORATIONS_NEW, hidden: true }]
    c.save!
  end
  out[kind] = { course: c.id, teacher: t.pseudonyms.first.id, student: s.pseudonyms.first.id }
end
puts JSON.generate(out)
