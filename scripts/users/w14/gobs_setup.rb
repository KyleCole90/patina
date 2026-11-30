# frozen_string_literal: true
# GET /grades as an observer (linked student rows).
require_relative "_reset"
root = Account.default
mk = lambda do |name, pronouns = nil|
  u = User.create!(name:, workflow_state: "registered", pronouns:)
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(' ', '_')}@example.com")
  [u, p]
end
obs, op = mk.call("Ob Server")
solo, sp = mk.call("Solo Watcher")
kid, _ = mk.call("Kid One", "she/her")
kid2, _ = mk.call("Kid Two")
c1 = Course.create!(name: "Art & Craft", account: root, workflow_state: "available")
c2 = Course.create!(name: "Math", account: root, workflow_state: "available")
c3 = Course.create!(name: "Hidden", account: root, workflow_state: "available")
c3.update!(hide_final_grades: true)
[[c1, kid, 85.0], [c2, kid, 77.25], [c3, kid, 50.0], [c2, kid2, nil]].each do |c, k, score|
  e = c.enroll_student(k, enrollment_state: "active")
  sc = e.find_score || e.scores.create!(course_score: true)
  sc.update_columns(current_score: score, final_score: score)
end
UserObservationLink.create_or_restore(student: kid, observer: obs, root_account: root)
UserObservationLink.create_or_restore(student: kid2, observer: obs, root_account: root)
c1.enroll_user(solo, "ObserverEnrollment", associated_user_id: kid.id, enrollment_state: "active")
Enrollment.where(type: "ObserverEnrollment").update_all(workflow_state: "active")
puts({ obs: op.id, solo: sp.id }.to_json)
