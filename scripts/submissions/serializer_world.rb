# Seeds a world on canvas_test_$SLOT for testing extended submission serializers:
# submission_comments, submission_html_comments, has_postable_comments, attachments,
# rubric_assessment, full_rubric_assessment, submission_history, read_state,
# assessment_request_json, and anonymous_user_display_json.
require "json"

# Reset tables cleanly
ActiveRecord::Base.connection.disable_referential_integrity do
  %w[
    assessment_requests allocation_rules rubric_assessments rubric_associations rubrics
    viewed_submission_comments submission_comments content_participations
    content_participation_counts versions submissions attachments folders
    assignments assignment_groups enrollments enrollment_states scores
    course_sections courses account_users pseudonyms users
    auditor_grade_change_records stream_item_instances stream_items
  ].each do |t|
    ActiveRecord::Base.connection.execute("DELETE FROM public.#{t}")
  end
end

root = Account.default
root.workflow_state = "active"
root.save!

# Create users
teacher = User.create!(name: "Prof Ada", short_name: "Ada", sortable_name: "Ada, Prof", workflow_state: "registered")
student1 = User.create!(name: "Bob Student", short_name: "Bob", sortable_name: "Student, Bob", workflow_state: "registered")
student2 = User.create!(name: "Cara Learner", short_name: "Cara", sortable_name: "Learner, Cara", workflow_state: "registered")
observer = User.create!(name: "Dan Observer", short_name: "Dan", sortable_name: "Observer, Dan", workflow_state: "registered")
admin = User.create!(name: "Eve Admin", short_name: "Eve", sortable_name: "Admin, Eve", workflow_state: "registered")
root.account_users.create!(user: admin)

# Course & enrollments
course = root.courses.create!(name: "Submissions Diff 101", workflow_state: "available")
course.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active")
course.enroll_user(student1, "StudentEnrollment", enrollment_state: "active")
course.enroll_user(student2, "StudentEnrollment", enrollment_state: "active")
oe = course.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active")
oe.update!(associated_user_id: student1.id)

# Assignment 1: normal with comments (plain, HTML, hidden, draft), attachments, history, rubric
a1 = course.assignments.create!(
  title: "Essay 1",
  points_possible: 20,
  grading_type: "points",
  submission_types: "online_text_entry,online_upload",
  workflow_state: "published",
  due_at: 2.days.from_now
)
a1.ensure_post_policy(post_manually: false)

# Submission 1: multiple attempts (versions/history) + attachment + comments + rubric
s1 = a1.submit_homework(student1, submission_type: "online_text_entry", body: "<p>First draft</p>")
att_sub = Attachment.create!(
  context: student1,
  user: student1,
  display_name: "essay.txt",
  filename: "essay.txt",
  content_type: "text/plain",
  size: 123,
  file_state: "available"
)
s1 = a1.submit_homework(student1, submission_type: "online_upload", attachments: [att_sub])
a1.grade_student(student1, grader: teacher, grade: "18")
s1.reload

# Comment attachment owned by assignment
att_comment = Attachment.create!(
  context: a1,
  user: teacher,
  display_name: "feedback.pdf",
  filename: "feedback.pdf",
  content_type: "application/pdf",
  size: 456,
  file_state: "available"
)
att_comment.ok_for_submission_comment = true

# Plain comment, HTML comment, comment with attachment, hidden comment, draft comment
s1.submission_comments.create!(author: teacher, comment: "Great job!", attempt: 1)
s1.submission_comments.create!(author: student1, comment: "<p>Thanks &amp; <b>cheers</b>!</p>", attempt: 2)
c_att = s1.submission_comments.build(author: teacher, comment: "See attached", attempt: 2)
c_att.attachments = [att_comment]
c_att.save!
s1.submission_comments.create!(author: teacher, comment: "Hidden note", hidden: true, draft: false)
s1.submission_comments.create!(author: teacher, comment: "Draft note", hidden: false, draft: true)

# Rubric + RubricAssociation + RubricAssessment
rubric = course.rubrics.create!(
  title: "Essay Rubric",
  user: teacher,
  points_possible: 20,
  data: [
    {
      id: "crit_1",
      description: "Clarity",
      points: 10.0,
      ratings: [
        { id: "rat_1", description: "Full", points: 10.0 },
        { id: "rat_2", description: "Half", points: 5.0 }
      ]
    },
    {
      id: "crit_2",
      description: "Depth",
      points: 10.0,
      ratings: [
        { id: "rat_3", description: "Full", points: 10.0 },
        { id: "rat_4", description: "Zero", points: 0.0 }
      ]
    }
  ]
)
rassoc = RubricAssociation.create!(
  rubric: rubric,
  association_object: a1,
  context: course,
  use_for_grading: true,
  purpose: "grading",
  workflow_state: "active"
)
RubricAssessment.create!(
  rubric: rubric,
  rubric_association: rassoc,
  user: student1,
  assessor: teacher,
  artifact: s1,
  assessment_type: "grading",
  score: 18.0,
  data: [
    { criterion_id: "crit_1", id: "rat_1", points: 10.0, comments: "Very clear" },
    { criterion_id: "crit_2", id: "rat_3", points: 8.0, comments: "Good depth" }
  ]
)

# Assignment 2: peer review + anonymous peer reviews + anonymous grading
a2 = course.assignments.create!(
  title: "Peer Review Lab",
  points_possible: 10,
  grading_type: "points",
  submission_types: "online_text_entry",
  workflow_state: "published",
  peer_reviews: true,
  anonymous_peer_reviews: false,
  anonymous_grading: true
)
a2.ensure_post_policy(post_manually: true)
s2a = a2.submit_homework(student1, submission_type: "online_text_entry", body: "<p>Lab 1</p>")
s2b = a2.submit_homework(student2, submission_type: "online_text_entry", body: "<p>Lab 2</p>")
ar1 = AssessmentRequest.create!(
  user: student1,
  asset: s2a,
  assessor: student2,
  assessor_asset: s2b,
  workflow_state: "assigned"
)
s2a.submission_comments.create!(author: student2, comment: "Peer feedback here", assessment_request: ar1)

# Assignment 3: anonymous peer reviews enabled
a3 = course.assignments.create!(
  title: "Anon Peer Review",
  points_possible: 10,
  grading_type: "points",
  submission_types: "online_text_entry",
  workflow_state: "published",
  peer_reviews: true,
  anonymous_peer_reviews: true
)
s3a = a3.submit_homework(student1, submission_type: "online_text_entry", body: "<p>Anon 1</p>")
s3b = a3.submit_homework(student2, submission_type: "online_text_entry", body: "<p>Anon 2</p>")
ar2 = AssessmentRequest.create!(
  user: student1,
  asset: s3a,
  assessor: student2,
  assessor_asset: s3b,
  workflow_state: "assigned"
)
s3a.submission_comments.create!(author: student2, comment: "Anon peer feedback", assessment_request: ar2, anonymous: true)

puts({
  course: course.id,
  users: { teacher: teacher.id, student1: student1.id, student2: student2.id, observer: observer.id, admin: admin.id },
  assignments: [a1.id, a2.id, a3.id],
  submissions: [s1.id, s2a.id, s2b.id, s3a.id],
  assessment_requests: [ar1.id, ar2.id]
}.to_json)
