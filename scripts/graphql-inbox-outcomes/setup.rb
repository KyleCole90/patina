# frozen_string_literal: true
# Seeds deterministic fixtures in the slot DB for graphql-inbox-outcomes HTTP parity tests.

require "json"

tag = "gio_#{Time.now.to_i}_#{rand(100_000)}"
root = Account.default
root.save! if root.new_record?
Account.site_admin

sub_acct = root.sub_accounts.create!(name: "Parity Sub Account #{tag}")
sub_acct.settings[:allow_assign_to_differentiation_tags] = { value: true }
sub_acct.save!

def make_user(root, name, short_name, email)
  u = User.create!(name:, short_name:, sortable_name: name)
  p = u.pseudonyms.create!(unique_id: email, account: root, workflow_state: "active")
  [u, p]
end

admin, admin_p = make_user(root, "Parity Admin", "Admin", "#{tag}_admin@example.com")
root.account_users.create!(user: admin)

teacher, teacher_p = make_user(root, "Parity Teacher", "Prof T", "#{tag}_teacher@example.com")
student, student_p = make_user(root, "Parity Student", "Stu S", "#{tag}_student@example.com")
student2, student2_p = make_user(root, "Parity Student Two", "Stu 2", "#{tag}_student2@example.com")
observer, _observer_p = make_user(root, "Parity Observer", "Obs O", "#{tag}_observer@example.com")
outsider, outsider_p = make_user(root, "Parity Outsider", "Out O", "#{tag}_outsider@example.com")

teacher.preferences[:inbox_labels] = ["Important", "FollowUp"]
teacher.save!

course = sub_acct.courses.create!(name: "Parity Outcomes Course", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
course.enroll_student(student2, enrollment_state: "active")
obs_enr = course.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active")
obs_enr.update!(associated_user: student)
dt_cat = course.group_categories.create!(name: "Parity Diff Tag Cat", non_collaborative: true)
dt_grp = course.groups.create!(name: "Parity Diff Tag", group_category: dt_cat)
dt_grp.add_user(student)

# Conversations (private + group + unread/archived/starred + twin conversations for write parity)
conv1 = Conversation.initiate([teacher, student], true, context_type: "Course", context_id: course.id, subject: "Homework Question")
cp_t1 = conv1.conversation_participants.find_by!(user_id: teacher.id)
cp_t1.add_message("Hello student, how is the homework?")
cp_s1 = conv1.conversation_participants.find_by!(user_id: student.id)
cp_s1.add_message("Going great, thank you!")

conv2 = Conversation.initiate([teacher, student, student2], false, context_type: "Course", context_id: course.id, subject: "Group Project")
cp_t2 = conv2.conversation_participants.find_by!(user_id: teacher.id)
cp_t2.add_message("Welcome to the group project")
cp_t2.update!(label: "starred", workflow_state: "archived")

# Twin conversations for UpdateConversationParticipants write parity
conv_wr = Conversation.initiate([teacher, student], false, context_type: "Course", context_id: course.id, subject: "Write Rails")
conv_wr.conversation_participants.find_by!(user_id: student.id).add_message("Ping rails")
conv_wu = Conversation.initiate([teacher, student], false, context_type: "Course", context_id: course.id, subject: "Write Rust")
conv_wu.conversation_participants.find_by!(user_id: student.id).add_message("Ping rust")

# Learning Outcomes & Groups
root.enable_feature!(:improved_outcomes_management)
Account.site_admin.enable_feature!(:outcomes_friendly_description)

course_root_grp = course.root_outcome_group
sub_grp1 = course_root_grp.child_outcome_groups.create!(title: "Unit 1 Outcomes", description: "First unit", context: course)
sub_grp2 = course_root_grp.child_outcome_groups.create!(title: "Unit 2 Outcomes", description: "Second unit", context: course)

lo1 = course.created_learning_outcomes.create!(
  short_description: "Algebra Fundamentals",
  display_name: "ALG-101",
  description: "<p>Solve linear equations and inequalities.</p>",
  calculation_method: "highest"
)
lo2 = course.created_learning_outcomes.create!(
  short_description: "Geometry Proofs",
  display_name: "GEO-201",
  description: "<p>Construct deductive geometric proofs.</p>",
  calculation_method: "decaying_average",
  calculation_int: 65
)
sub_grp1.add_outcome(lo1)
sub_grp2.add_outcome(lo2)
OutcomeFriendlyDescription.create!(
  learning_outcome: lo1,
  context: course,
  description: "Friendly algebra note"
)

global_root_grp = LearningOutcomeGroup.global_root_outcome_group

# Rubrics (2 bookmarked rubrics in course, 1 associated with an assignment)
r1 = course.rubrics.create!(
  title: "Essay Rubric",
  points_possible: 10.0,
  free_form_criterion_comments: false,
  hide_points: false,
  rating_order: "descending",
  button_display: "numeric",
  data: [
    {
      id: "crit_1",
      description: "Clarity",
      long_description: "Clear writing",
      points: 10.0,
      criterion_use_range: false,
      ignore_for_scoring: false,
      learning_outcome_id: lo1.id,
      mastery_points: 6.0,
      ratings: [
        { id: "r_1", description: "Full Marks", long_description: "Excellent", points: 10.0 },
        { id: "r_2", description: "No Marks", long_description: "Missing", points: 0.0 }
      ]
    }
  ]
)
r1.associate_with(course, course, purpose: "bookmark")
a1 = course.assignments.create!(title: "Essay Assignment", points_possible: 10.0, workflow_state: "published")
r1.associate_with(a1, course, purpose: "grading", use_for_grading: true)

r2 = course.rubrics.create!(
  title: "Lab Rubric",
  points_possible: 5.0,
  free_form_criterion_comments: true,
  hide_points: true,
  rating_order: "ascending",
  button_display: "points",
  data: [
    {
      id: "crit_2",
      description: "Accuracy",
      long_description: "",
      points: 5.0,
      criterion_use_range: true,
      ignore_for_scoring: true,
      ratings: [
        { id: "r_3", description: "Correct", long_description: "", points: 5.0 }
      ]
    }
  ]
)
r2.associate_with(course, course, purpose: "bookmark")

puts JSON.pretty_generate(
  root_account_id: root.id,
  sub_account_id: sub_acct.id,
  admin_id: admin.id,
  admin_pseudonym_id: admin_p.id,
  teacher_id: teacher.id,
  teacher_pseudonym_id: teacher_p.id,
  student_id: student.id,
  student_pseudonym_id: student_p.id,
  student2_id: student2.id,
  student2_pseudonym_id: student2_p.id,
  outsider_id: outsider.id,
  outsider_pseudonym_id: outsider_p.id,
  course_id: course.id,
  conv1_id: conv1.id,
  conv2_id: conv2.id,
  conv_wr_id: conv_wr.id,
  conv_wu_id: conv_wu.id,
  course_root_group_id: course_root_grp.id,
  sub_group1_id: sub_grp1.id,
  sub_group2_id: sub_grp2.id,
  global_root_group_id: global_root_grp.id,
  rubric1_id: r1.id,
  rubric2_id: r2.id
)
