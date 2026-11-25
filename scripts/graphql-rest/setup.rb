# frozen_string_literal: true

# Seeds twin fixtures for the wave 6 graphql-rest HTTP parity diff
# (http_diff.py). Twin "a" takes the Rails requests, twin "b" the Rust
# ones; each twin has its own root account, so per-root-account rows
# (custom grade statuses, scores) can't collide. Reads go to twin a on
# both servers. Prints one JSON object: the ids of both twins.

require "json"

Account.site_admin.enable_feature!(:custom_gradebook_statuses)
Account.site_admin.enable_feature!(:scheduled_feedback_releases)
tag = "gqlw6_#{Time.now.to_i}_#{rand(100_000)}"
now = Time.now.utc

def make_user(root, tag, key, name)
  u = User.create!(name:, short_name: name, sortable_name: name)
  p = u.pseudonyms.create!(unique_id: "#{tag}_#{key}@example.com", account: root, workflow_state: "active")
  [u, p]
end

def twin(tag, suffix, now)
  t = "#{tag}_#{suffix}"
  root = Account.create!(name: "GQL W6 Root #{suffix}")
  root.enable_feature!(:educator_dashboard) rescue nil
  ids = { root_account_id: root.id }
  users = {}
  %w[teacher student student2 observer outsider admin invitee].each do |k|
    u, p = make_user(root, t, k, "W6 #{k.capitalize}")
    users[k] = u
    ids[k.to_sym] = { user_id: u.id, pseudonym_id: p.id }
  end
  root.account_users.create!(user: users["admin"])

  course = root.courses.create!(name: "W6 Course", workflow_state: "available")
  course.enable_feature!(:enhanced_rubrics) rescue nil
  course.enable_feature!(:final_grades_override) rescue nil
  course.allow_final_grade_override = true
  course.save!
  course.enroll_teacher(users["teacher"], enrollment_state: "active")
  se = course.enroll_student(users["student"], enrollment_state: "active")
  course.enroll_student(users["student2"], enrollment_state: "active")
  oe = course.enroll_user(users["observer"], "ObserverEnrollment", enrollment_state: "active")
  oe.update!(associated_user_id: users["student"].id)
  ids[:course_id] = course.id
  ids[:student_enrollment_id] = se.id

  # graded, posted submission with a teacher comment (GetRecentGrades,
  # GetSubmissionDetails) and an ungraded one for the student to comment on
  ag = course.assignment_groups.create!(name: "W6 Group")
  ids[:assignment_group_id] = ag.id
  a1 = course.assignments.create!(title: "W6 Graded", assignment_group: ag, points_possible: 10,
                                  submission_types: "online_text_entry", workflow_state: "published",
                                  due_at: now - 2.days)
  a1.submit_homework(users["student"], submission_type: "online_text_entry", body: "answer")
  a1.grade_student(users["student"], grade: "8", grader: users["teacher"])
  sub1 = a1.submission_for_student(users["student"])
  sub1.add_comment(author: users["teacher"], comment: "Nice work")
  a2 = course.assignments.create!(title: "W6 Comment Target", assignment_group: ag, points_possible: 5,
                                  submission_types: "online_text_entry", workflow_state: "published")
  a2.submit_homework(users["student"], submission_type: "online_text_entry", body: "draft")
  sub2 = a2.submission_for_student(users["student"])
  a3 = course.assignments.create!(title: "W6 Post Policy", assignment_group: ag, points_possible: 5,
                                  workflow_state: "published")
  ids.merge!(assignment_id: a1.id, submission_id: sub1.id, comment_submission_id: sub2.id,
             comment_submission_attempt: sub2.attempt, post_policy_assignment_id: a3.id)

  # groups, external tool, conversation
  gc = course.group_categories.create!(name: "W6 Sets")
  grp = course.groups.create!(name: "W6 Group One", group_category: gc)
  grp.add_user(users["student"], "accepted")
  course.context_external_tools.create!(
    name: "W6 Homework Tool", description: "submit here", consumer_key: "k", shared_secret: "s",
    url: "https://example.com/launch", settings: { homework_submission: { url: "https://example.com/hw" } }
  )
  conv = users["teacher"].initiate_conversation([users["student"]], nil, subject: "W6 hello")
  conv.add_message("Message body for the dashboard")

  # announcement for the read-state mutation
  ann = course.announcements.create!(title: "W6 Announcement", message: "<p>read me</p>", user: users["teacher"])
  ids[:announcement_id] = ann.id

  # comment bank items owned by the teacher (update, delete, refused)
  ids[:bank_update_id] = CommentBankItem.create!(course:, user: users["teacher"], comment: "update me").id
  ids[:bank_delete_id] = CommentBankItem.create!(course:, user: users["teacher"], comment: "delete me").id
  ids[:bank_refused_id] = CommentBankItem.create!(course:, user: users["teacher"], comment: "not yours").id

  # custom grade statuses on this twin's root account (Rails allows 3; the
  # create case adds the third, SetOverrideStatus uses the renamed one)
  ids[:status_update_id] = root.custom_grade_statuses.create!(name: "Late-ish", color: "#00FF00", created_by: users["admin"]).id
  ids[:status_delete_id] = root.custom_grade_statuses.create!(name: "Gone", color: "#0000FF", created_by: users["admin"]).id

  # rubric
  rubric = Rubric.create!(context: course, title: "W6 Rubric", user: users["teacher"],
                          data: [{ description: "Crit", points: 5, id: "c1", ratings: [{ description: "Full", points: 5, id: "r1" }] }])
  ids[:rubric_id] = rubric.id

  # invitations (pending) for accept/reject/refused
  inv_course = root.courses.create!(name: "W6 Invite Course", workflow_state: "available")
  ids[:invite_accept_uuid] = inv_course.enroll_user(users["invitee"], "TeacherEnrollment", enrollment_state: "invited").uuid
  inv_course2 = root.courses.create!(name: "W6 Invite Course 2", workflow_state: "available")
  ids[:invite_reject_uuid] = inv_course2.enroll_user(users["invitee"], "StudentEnrollment", enrollment_state: "invited").uuid
  inv_course3 = root.courses.create!(name: "W6 Invite Course 3", workflow_state: "available")
  ids[:invite_student_accept_uuid] = inv_course3.enroll_user(users["invitee"], "StudentEnrollment", enrollment_state: "invited").uuid
  inv_course4 = root.courses.create!(name: "W6 Invite Course 4", workflow_state: "available")
  ids[:invite_refused_uuid] = inv_course4.enroll_user(users["invitee"], "TaEnrollment", enrollment_state: "invited").uuid
  ids[:invite_course_ids] = [inv_course.id, inv_course2.id, inv_course3.id, inv_course4.id]
  ids
end

puts JSON.generate(a: twin(tag, "a", now), b: twin(tag, "b", now))
