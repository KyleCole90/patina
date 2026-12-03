# Seeds canvas_test_$SLOT for gate 1 of the Turnitin score in the
# submission page header. Per server: a course with a teacher, a student
# with a graded and posted submission carrying turnitin_data, a peer
# reviewer assigned to it, a student of another course, and a second
# assignment whose turnitin_settings say "never".
require "json"
tag = SecureRandom.hex(4)
out = {}
pz = ->(u) { (u.pseudonyms.first || u.pseudonyms.create!(unique_id: "tii#{u.id}@example.com", account: Account.default)).id }
%w[rails rust].each do |side|
  course = Account.default.courses.create!(name: "TII #{side} #{tag}", workflow_state: "available")
  teacher = User.create!(name: "TII Teacher")
  course.enroll_teacher(teacher, enrollment_state: "active")
  s1, s2 = (1..2).map { |i| User.create!(name: "TII Student #{i}").tap { |u| course.enroll_student(u, enrollment_state: "active") } }
  stranger = User.create!(name: "TII Stranger")
  Account.default.courses.create!(name: "TII other", workflow_state: "available").enroll_student(stranger, enrollment_state: "active")
  make = lambda do |title, settings|
    a = course.assignments.create!(title:, points_possible: 10, submission_types: "online_text_entry", peer_reviews: true, workflow_state: "published")
    a.update_column(:turnitin_settings, settings) if settings
    sub = a.submit_homework(s1, body: "essay", submission_type: "online_text_entry")
    a.grade_student(s1, grader: teacher, score: 8)
    sub.reload
    sub.update_column(:turnitin_data, { sub.asset_string => { similarity_score: 42, state: "acceptable", status: "scored" } })
    a.submit_homework(s2, body: "other", submission_type: "online_text_entry")
    a.assign_peer_review(s2, s1)
    a
  end
  a = make.call("TII a", nil)
  never = make.call("TII never", { originality_report_visibility: "never" })
  subs = Submission.where(assignment: [a, never]).order(:id).to_a
  extra = { sec: course.default_section.id }
  subs.each do |sb|
    k = "#{sb.assignment_id == a.id ? 'a' : 'n'}#{sb.user_id == s1.id ? 1 : 2}"
    extra[:"sub_#{k}"] = sb.id
    extra[:"si_#{k}"] = StreamItem.where(asset: sb).pick(:id)
  end
  out[side] = extra.compact.merge(course: course.id, a: a.id, never: never.id, s1: s1.id, s2: s2.id, t: teacher.id, x: stranger.id,
                t_p: pz.(teacher), s1_p: pz.(s1), s2_p: pz.(s2), x_p: pz.(stranger))
end
puts JSON.generate(out)
