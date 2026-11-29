# Seeds canvas_test_$SLOT: submissions with media comments, for submission_json parity.
require "json"
root = Account.default
tag = SecureRandom.hex(4)
def mk(root, name, tag)
  u = User.create!(name:, short_name: name.split.first, workflow_state: "registered")
  [u, root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}").id]
end
teacher, tp = mk(root, "Tess Teacher", tag)
s1, p1 = mk(root, "Sam One", tag)
s2, p2 = mk(root, "Sue Two", tag)
_o, po = mk(root, "Otto Outsider", tag)
course = root.courses.create!(name: "MC #{tag}", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")
course.enroll_student(s2, enrollment_state: "active")
a = course.assignments.create!(title: "media", points_possible: 10, submission_types: "media_recording", workflow_state: "published")
mo = MediaObject.create!(media_id: "0_vid#{tag}", media_type: "video", context: s1, user: s1, title: "my clip")
a.submit_homework(s1, submission_type: "media_recording", media_comment_id: mo.media_id, media_comment_type: "video")
mo2 = MediaObject.create!(media_id: "0_aud #{tag}", media_type: "audio", context: s2, user: s2)
a.submit_homework(s2, submission_type: "media_recording", media_comment_id: mo2.media_id, media_comment_type: "audio")
sub1 = a.submission_for_student(s1)
sub1.add_comment(author: teacher, comment: "<p>see the clip</p>", media_comment_id: mo.media_id, media_comment_type: "video")
sub1.add_comment(author: s1, comment: "", media_comment_id: "0_reply#{tag}", media_comment_type: "audio")
sub1.add_comment(author: s1, comment: "plain")
puts({ root: root.id, course: course.id, a: a.id, s1: s1.id, s2: s2.id, teacher: tp, t1: p1, t2: p2, out: po }.to_json)
