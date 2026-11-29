# Seeds canvas_test_$SLOT: peer review allocate against locked assignments.
require "json"
root = Account.default
tag = SecureRandom.hex(4)
def mk(root, name, tag, tz = nil)
  u = User.create!(name:, workflow_state: "registered", time_zone: tz)
  [u, root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}").id]
end
teacher, tp = mk(root, "Al Teacher", tag)
s1, p1 = mk(root, "Al One", tag)
s2, p2 = mk(root, "Al Two", tag)
s3, p3 = mk(root, "Al Denver", tag, "America/Denver")
course = root.courses.create!(name: "Alloc #{tag}", workflow_state: "available")
course.enable_feature!(:peer_review_allocation_and_grading)
course.enroll_teacher(teacher, enrollment_state: "active")
[s1, s2, s3].each { |s| course.enroll_student(s, enrollment_state: "active") }
mk_a = lambda do |title, **dates|
  a = course.assignments.create!(title:, points_possible: 10, submission_types: "online_text_entry", workflow_state: "published",
                                 peer_reviews: true, peer_review_count: 1, **dates)
  a
end
future = mk_a.("future", unlock_at: Time.zone.parse("2031-02-03 04:05:06"))
past = mk_a.("past", lock_at: Time.zone.parse("2020-07-08 09:10:11"), due_at: Time.zone.parse("2020-07-01 00:00:00"))
both = mk_a.("both", unlock_at: Time.zone.parse("2031-02-03 04:05:06"), lock_at: Time.zone.parse("2032-01-01 00:00:00"))
open_a = mk_a.("open")
[future, past, both].product([s1, s2, s3]).each { |a, s| a.submit_homework(s, submission_type: "online_text_entry", body: "x") }
# a section override that moves the lock date for s1 only
ov = past.assignment_overrides.create!(title: "ov", set_type: "ADHOC", lock_at: Time.zone.parse("2021-03-04 05:06:07"), lock_at_overridden: true)
ov.assignment_override_students.create!(user: s1)
puts({ root: root.id, course: course.id, future: future.id, past: past.id, both: both.id, open: open_a.id,
       teacher: tp, s1: p1, s2: p2, s3: p3 }.to_json)
