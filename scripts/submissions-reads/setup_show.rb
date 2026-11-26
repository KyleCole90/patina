# Seeds canvas_test_$SLOT for submissions#show, anonymous_submissions#show, and submissions/downloads#show.
# Prints one JSON line of ids and pseudonyms.
require "json"

root = Account.default
tag = SecureRandom.hex(4)

def mk(root, name, tag)
  u = User.create!(name:, short_name: name.split.first, workflow_state: "registered")
  p = root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}")
  [u, p.id]
end

teacher, p_teacher = mk(root, "Tess Teacher", tag)
s1, p_s1 = mk(root, "Sam Student", tag)
s2, p_s2 = mk(root, "Sue Peer", tag)
obs, p_obs = mk(root, "Ollie Observer", tag)
ta, p_ta = mk(root, "Tad LimitedTA", tag)
outsider, p_out = mk(root, "Otto Outsider", tag)

course = root.courses.create!(name: "SubShow #{tag}", workflow_state: "available")
sec1 = course.course_sections.create!(name: "Sec One")
sec2 = course.course_sections.create!(name: "Sec Two")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active", section: sec1)
course.enroll_student(s2, enrollment_state: "active", section: sec2)
course.enroll_user(obs, "ObserverEnrollment", enrollment_state: "active", associated_user_id: s1.id, section: sec1)
course.enroll_ta(ta, enrollment_state: "active", section: sec2, limit_privileges_to_course_section: true)

# 1. Plain assignment with rubric, rubric assessment, comments + attachment, allowed_attempts, omit_from_final_grade
asg_plain = course.assignments.create!(
  title: "Essay #{tag}",
  points_possible: 20,
  grading_type: "points",
  submission_types: "online_text_entry,online_upload",
  due_at: 2.days.from_now,
  allowed_attempts: 3,
  omit_from_final_grade: true,
  workflow_state: "published"
)
sub_plain = asg_plain.submit_homework(s1, submission_type: "online_text_entry", body: "<p>My essay</p>")
asg_plain.grade_student(s1, grade: "18", grader: teacher)
sub_plain.reload
sub_plain.update_column(:posted_at, Time.now.utc)
c_att = Attachment.create!(context: asg_plain, user: teacher, filename: "feedback.txt", display_name: "feedback.txt",
                           content_type: "text/plain", uploaded_data: StringIO.new("good job"))
c1 = sub_plain.add_comment(author: teacher, comment: "Nice work on this!", attachments: [c_att])
c2 = sub_plain.add_comment(author: s1, comment: "Thanks teacher!")

rubric = course.rubrics.create!(
  title: "Essay Rubric",
  points_possible: 20,
  data: [
    {
      id: "crit1", description: "Clarity", long_description: "Clear writing", points: 20,
      ratings: [
        { id: "r1", description: "Full Marks", long_description: "Very clear", points: 20 },
        { id: "r2", description: "No Marks", long_description: "Unclear", points: 0 }
      ]
    }
  ]
)
ra_assoc = rubric.associate_with(asg_plain, course, purpose: "grading", use_for_grading: false)
ra_assoc.assess(
  user: s1, assessor: teacher, artifact: sub_plain,
  assessment: { assessment_type: "grading", criterion_crit1: { points: 18, comments: "Good clarity" } }
)

# 2. Muted / manually posted assignment (unposted grade hidden from student)
asg_muted = course.assignments.create!(
  title: "Muted #{tag}",
  points_possible: 10,
  grading_type: "percent",
  submission_types: "online_text_entry",
  workflow_state: "published"
)
asg_muted.post_policy.update!(post_manually: true)
asg_muted.submit_homework(s1, submission_type: "online_text_entry", body: "<p>secret</p>")
asg_muted.grade_student(s1, grade: "90%", grader: teacher)

# 3. Peer review (non-anonymous) + anonymous peer review
asg_pr = course.assignments.create!(
  title: "PeerRev #{tag}",
  points_possible: 10,
  grading_type: "letter_grade",
  submission_types: "online_text_entry",
  peer_reviews: true,
  workflow_state: "published"
)
sub_pr = asg_pr.submit_homework(s1, submission_type: "online_text_entry", body: "<p>peer body</p>")
asg_pr.submit_homework(s2, submission_type: "online_text_entry", body: "<p>s2 peer body</p>")
asg_pr.assign_peer_review(s2, s1)

asg_anon_pr = course.assignments.create!(
  title: "AnonPeerRev #{tag}",
  points_possible: 10,
  grading_type: "pass_fail",
  submission_types: "online_text_entry",
  peer_reviews: true,
  anonymous_peer_reviews: true,
  workflow_state: "published"
)
sub_anon_pr = asg_anon_pr.submit_homework(s1, submission_type: "online_text_entry", body: "<p>anon peer body</p>")
asg_anon_pr.submit_homework(s2, submission_type: "online_text_entry", body: "<p>s2 anon body</p>")
asg_anon_pr.assign_peer_review(s2, s1)

# 4. Anonymous grading assignment (teacher refused on submissions#show!)
asg_anon_grade = course.assignments.create!(
  title: "AnonGrade #{tag}",
  points_possible: 10,
  submission_types: "online_text_entry",
  anonymous_grading: true,
  workflow_state: "published"
)
asg_anon_grade.submit_homework(s1, submission_type: "online_text_entry", body: "<p>anon graded</p>")

# 5. Upload submission for ?download= test
asg_upload = course.assignments.create!(
  title: "Upload #{tag}",
  points_possible: 10,
  submission_types: "online_upload",
  workflow_state: "published"
)
sub_att = Attachment.create!(context: s1, user: s1, filename: "paper.pdf", display_name: "paper.pdf",
                             content_type: "application/pdf", uploaded_data: StringIO.new("%PDF-1.4\n"))
sub_up = asg_upload.submit_homework(s1, submission_type: "online_upload", attachments: [sub_att])
sub_up_att = sub_up.attachments.first

# 6. Excused submission
asg_exc = course.assignments.create!(
  title: "Excused #{tag}",
  points_possible: 10,
  grading_type: "points",
  submission_types: "online_text_entry",
  workflow_state: "published"
)
asg_exc.grade_student(s1, excused: true, grader: teacher)

puts({
  course: course.id,
  teacher: { id: teacher.id, p: p_teacher },
  s1: { id: s1.id, p: p_s1 },
  s2: { id: s2.id, p: p_s2 },
  obs: { id: obs.id, p: p_obs },
  ta: { id: ta.id, p: p_ta },
  out: { id: outsider.id, p: p_out },
  asg_plain: asg_plain.id,
  asg_muted: asg_muted.id,
  asg_pr: asg_pr.id,
  asg_anon_pr: asg_anon_pr.id,
  anon_pr_id: sub_anon_pr.reload.anonymous_id,
  asg_anon_grade: asg_anon_grade.id,
  asg_upload: asg_upload.id,
  sub_att_id: sub_up_att.id,
  c_att_id: c_att.id,
  c1_id: c1.id,
  asg_exc: asg_exc.id
}.to_json)
