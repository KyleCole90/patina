# Seeds canvas_test_$SLOT for Gate 1 HTTP parity of the `submissions` route group
# and prints JSON with IDs and bearer tokens for teacher, student1, student2, observer, admin.
require "json"

ActiveRecord::Base.connection.disable_referential_integrity do
  %w[
    assessment_requests allocation_rules rubric_assessments rubric_associations rubrics
    discussion_entry_participants discussion_entries discussion_topics
    viewed_submission_comments submission_comments content_participations
    content_participation_counts versions submissions attachments folders
    assignments assignment_groups enrollments enrollment_states scores
    course_sections courses account_users access_tokens pseudonyms users
    user_preference_values auditor_grade_change_records stream_item_instances stream_items
  ].each do |t|
    ActiveRecord::Base.connection.execute("DELETE FROM public.#{t}")
  end
end

root = Account.default
root.workflow_state = "active"
root.save!

def mk_user(root, name, short, sortable, login_id)
  u = User.create!(name:, short_name: short, sortable_name: sortable, workflow_state: "registered")
  p = root.pseudonyms.create!(user: u, unique_id: login_id, sis_user_id: "sis_#{login_id}")
  tok = u.access_tokens.create!(developer_key: DeveloperKey.default, purpose: "test")
  [u, tok.full_token, p.id]
end

teacher, teacher_tok, teacher_pid = mk_user(root, "Prof Ada", "Ada", "Ada, Prof", "teacher_sub")
student1, student1_tok, student1_pid = mk_user(root, "Bob Student", "Bob", "Student, Bob", "student1_sub")
student2, student2_tok, student2_pid = mk_user(root, "Cara Learner", "Cara", "Learner, Cara", "student2_sub")
student3, student3_tok, _student3_pid = mk_user(root, "Drew Inactive", "Drew", "Inactive, Drew", "student3_sub")
observer, observer_tok, observer_pid = mk_user(root, "Dan Observer", "Dan", "Observer, Dan", "observer_sub")
admin, admin_tok, admin_pid = mk_user(root, "Eve Admin", "Eve", "Admin, Eve", "admin_sub")
root.account_users.create!(user: admin)

course = root.courses.create!(name: "Submissions Parity 101", workflow_state: "available")
sec1 = course.course_sections.create!(name: "Section A", sis_source_id: "sec1-sis-parity")
sec2 = course.course_sections.create!(name: "Section B")

course.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active", section: sec1)
e1 = course.enroll_user(student1, "StudentEnrollment", enrollment_state: "active", section: sec1)
e2 = course.enroll_user(student2, "StudentEnrollment", enrollment_state: "active", section: sec2)
course.enroll_user(student3, "StudentEnrollment", enrollment_state: "inactive", section: sec1)
oe = course.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active", section: sec1)
oe.update!(associated_user_id: student1.id)

# Assignment 1: normal graded assignment with comments, history, attachment, rubric
a1 = course.assignments.create!(
  title: "Essay 1",
  points_possible: 20,
  grading_type: "points",
  submission_types: "online_text_entry,online_upload",
  allowed_extensions: %w[txt pdf],
  workflow_state: "published",
  due_at: 2.days.from_now
)
a1.ensure_post_policy(post_manually: false)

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

c1 = s1.submission_comments.create!(author: teacher, comment: "Great job!", attempt: 1)
c2 = s1.submission_comments.create!(author: student1, comment: "<p>Thanks &amp; <b>cheers</b>!</p>", attempt: 2)
c_hidden = s1.submission_comments.create!(author: teacher, comment: "Hidden note", hidden: true, draft: false)
c_draft = s1.submission_comments.create!(author: teacher, comment: "Draft note", hidden: false, draft: true)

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
  score: 10.0,
  data: [{ criterion_id: "crit_1", id: "rat_1", points: 10.0, comments: "Clear" }]
)

# Mark unread preferences on s1 for student1
student1.mark_submission_annotations_unread!(s1)
student1.mark_rubric_assessments_unread!(s1)

# Student 2 submitted but ungraded on a1
s1_2 = a1.submit_homework(student2, submission_type: "online_text_entry", body: "<p>Bob's peer</p>")

# Assignment 2: peer reviews + anonymous grading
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
s2_1 = a2.submit_homework(student1, submission_type: "online_text_entry", body: "<p>Lab 1</p>")
s2_2 = a2.submit_homework(student2, submission_type: "online_text_entry", body: "<p>Lab 2</p>")
ar1 = AssessmentRequest.create!(
  user: student1,
  asset: s2_1,
  assessor: student2,
  assessor_asset: s2_2,
  workflow_state: "assigned"
)
s2_1.submission_comments.create!(author: student2, comment: "Peer feedback", assessment_request: ar1)

# Assignment 3: anonymous peer reviews
a3 = course.assignments.create!(
  title: "Anon Peer Review",
  points_possible: 10,
  grading_type: "points",
  submission_types: "online_text_entry",
  workflow_state: "published",
  peer_reviews: true,
  anonymous_peer_reviews: true
)
s3_1 = a3.submit_homework(student1, submission_type: "online_text_entry", body: "<p>Anon 1</p>")
s3_2 = a3.submit_homework(student2, submission_type: "online_text_entry", body: "<p>Anon 2</p>")
ar2 = AssessmentRequest.create!(
  user: student1,
  asset: s3_1,
  assessor: student2,
  assessor_asset: s3_2,
  workflow_state: "assigned"
)

# Separate course with peer_review_allocation_and_grading enabled for allocate write parity
course_alloc = root.courses.create!(name: "Peer Alloc 101", workflow_state: "available")
course_alloc.enable_feature!(:peer_review_allocation_and_grading)
course_alloc.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active")
course_alloc.enroll_user(student1, "StudentEnrollment", enrollment_state: "active")
course_alloc.enroll_user(student2, "StudentEnrollment", enrollment_state: "active")
a_alloc = course_alloc.assignments.create!(
  title: "Alloc Essay",
  points_possible: 10,
  grading_type: "points",
  submission_types: "online_text_entry",
  workflow_state: "published",
  peer_reviews: true,
  peer_review_count: 1,
  peer_review_submission_required: true,
  peer_review_across_sections: true
)
a_alloc.create_peer_review_sub_assignment!(
  peer_reviews: true,
  points_possible: 5,
  unlock_at: 1.day.ago,
  lock_at: 2.days.from_now
)
a_alloc.submit_homework(student1, submission_type: "online_text_entry", body: "<p>Alloc 1</p>")
a_alloc.submit_homework(student2, submission_type: "online_text_entry", body: "<p>Alloc 2</p>")

# Checkpointed discussion assignment with discussion entries for Target 1 parity
root.enable_feature!(:discussion_checkpoints)
a_ckpt = course.assignments.create!(
  title: "Checkpointed Discussion",
  points_possible: 20,
  grading_type: "points",
  submission_types: "discussion_topic",
  workflow_state: "published",
  has_sub_assignments: true
)
ckpt1 = a_ckpt.sub_assignments.create!(
  context: course,
  title: "Reply to Topic",
  points_possible: 10,
  sub_assignment_tag: CheckpointLabels::REPLY_TO_TOPIC,
  due_at: 2.days.from_now,
  workflow_state: "published"
)
ckpt2 = a_ckpt.sub_assignments.create!(
  context: course,
  title: "Reply to Entry",
  points_possible: 10,
  sub_assignment_tag: CheckpointLabels::REPLY_TO_ENTRY,
  due_at: 3.days.from_now,
  workflow_state: "published"
)
topic_ckpt = a_ckpt.discussion_topic || course.discussion_topics.create!(
  title: "Checkpointed Topic",
  assignment: a_ckpt,
  workflow_state: "active"
)
topic_ckpt.update!(title: "Checkpointed Topic", reply_to_entry_required_count: 1, workflow_state: "active")
entry_root = topic_ckpt.discussion_entries.create!(user: student1, message: "<p>Root post</p>")
topic_ckpt.discussion_entries.create!(user: student2, parent_id: entry_root.id, root_entry_id: entry_root.id, message: "<p>Peer reply</p>")
topic_ckpt.discussion_entries.create!(user: student1, parent_id: entry_root.id, root_entry_id: entry_root.id, message: "<p>Follow up</p>")
ckpt1.submissions.find_or_create_by!(user: student1)
ckpt2.submissions.find_or_create_by!(user: student1)
a_ckpt.submissions.find_or_create_by!(user: student1)

# Draft (unpublished) assignment in course_alloc for 403 comment parity
a_draft = course_alloc.assignments.create!(
  title: "Draft Assignment",
  points_possible: 10,
  grading_type: "points",
  submission_types: "online_text_entry",
  workflow_state: "unpublished"
)

# Peer review sub-assignment with anonymous grading for update_anonymous parity
a_pr_parent = course_alloc.assignments.create!(
  title: "Anon PR Parent",
  points_possible: 10,
  peer_reviews: true,
  anonymous_grading: true,
  workflow_state: "published"
)
a_pr_sub = a_pr_parent.create_peer_review_sub_assignment!(
  peer_reviews: true,
  anonymous_grading: true,
  points_possible: 10
)
s_pr_sub = a_pr_sub.submit_homework(student1, submission_type: "online_text_entry", body: "peer review")

puts({
  course_id: course.id,
  course_alloc_id: course_alloc.id,
  a_alloc_id: a_alloc.id,
  a_ckpt_id: a_ckpt.id,
  a_draft_id: a_draft.id,
  a_pr_parent_id: a_pr_parent.id,
  a_pr_sub_id: a_pr_sub.id,
  s_pr_sub_id: s_pr_sub.id,
  s_pr_sub_anon_id: s_pr_sub.anonymous_id,
  sec1_id: sec1.id,
  sec2_id: sec2.id,
  teacher_id: teacher.id,
  student1_id: student1.id,
  student2_id: student2.id,
  student3_id: student3.id,
  observer_id: observer.id,
  admin_id: admin.id,
  tokens: {
    teacher: teacher_tok,
    student1: student1_tok,
    student2: student2_tok,
    observer: observer_tok,
    admin: admin_tok
  },
  pseudonyms: {
    teacher: teacher_pid,
    student1: student1_pid,
    student2: student2_pid,
    observer: observer_pid,
    admin: admin_pid
  },
  a1_id: a1.id,
  a2_id: a2.id,
  a3_id: a3.id,
  s1_id: s1.id,
  s1_anon_id: s1.anonymous_id,
  s1_2_id: s1_2.id,
  s2_1_id: s2_1.id,
  s2_1_anon_id: s2_1.anonymous_id,
  s2_2_id: s2_2.id,
  s3_1_id: s3_1.id,
  att_sub_id: att_sub.id,
  att_sub_folder_id: att_sub.folder_id,
  c1_id: c1.id,
  c2_id: c2.id,
  c_hidden_id: c_hidden.id,
  c_draft_id: c_draft.id,
  ar1_id: ar1.id,
  ar2_id: ar2.id
}.to_json)
