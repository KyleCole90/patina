# Seeds canvas_test_$SLOT: peer review sub assignments for
# include[]=peer_review_submissions. Prints one JSON line.
require "json"
root = Account.default
tag = SecureRandom.hex(4)
def mk(root, name, tag)
  u = User.create!(name:, short_name: name.split.first, workflow_state: "registered")
  [u, root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}").id]
end
teacher, tt = mk(root, "Tess Teacher", tag)
s1, t1 = mk(root, "Sam One", tag)
s2, t2 = mk(root, "Sue Two", tag)
s3, = mk(root, "Sid Three", tag)
out = { teacher: tt, t1:, t2:, s1: s1.id, s2: s2.id, s3: s3.id }
%w[on off].each do |mode|
  course = root.courses.create!(name: "PRS #{mode} #{tag}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  [s1, s2, s3].each { |s| course.enroll_student(s, enrollment_state: "active") }
  course.enable_feature!(:peer_review_allocation_and_grading)
  a = course.assignments.create!(title: "PR", peer_reviews: true, peer_review_count: 2, submission_types: "online_text_entry")
  prsa = a.create_peer_review_sub_assignment!(peer_reviews: true, peer_review_count: 2)
  a.submit_homework(s1, submission_type: "online_text_entry", body: "My work")
  a.assign_peer_review(s1, s2).complete!
  a.assign_peer_review(s2, s1).complete!
  prsa.submit_homework(s1, submission_type: "online_text_entry", body: "peer_review")
  plain = course.assignments.create!(title: "No PR", submission_types: "online_text_entry")
  plain.submit_homework(s2, submission_type: "online_text_entry", body: "x")
  nopr = course.assignments.create!(title: "PR no sub asg", peer_reviews: true, submission_types: "online_text_entry")
  course.disable_feature!(:peer_review_allocation_and_grading) if mode == "off"
  out[mode] = { course: course.id, a: a.id, prsa: prsa.id, plain: plain.id, nopr: nopr.id }
end
puts out.to_json
