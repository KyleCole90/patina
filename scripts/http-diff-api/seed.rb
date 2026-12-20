# frozen_string_literal: true

# w31 http-diff-api replay fixtures: one populated course (and its account,
# users, groups, files, calendar, inbox) that the /api/v1 route templates
# recorded by capture.py are mapped onto. Writes the ids as JSON to ARGV[0].
require "json"
root = Account.default
tag = "w31api"
mk = lambda do |name|
  u = User.create!(name: "W31 #{name}", sortable_name: "#{name}, W31", short_name: "W31 #{name}")
  p = u.pseudonyms.create!(unique_id: "w31_#{name.downcase}_#{tag}", account: root, sis_user_id: "sis_#{name.downcase}")
  u.communication_channels.create!(path: "w31_#{name.downcase}@example.com", path_type: "email") { |cc| cc.workflow_state = "active" }
  [u, p]
end
teacher, tp = mk.call("Teacher")
student, sp = mk.call("Student")
student2, _sp2 = mk.call("Student2")
ta, tap = mk.call("Ta")
observer, op = mk.call("Observer")
admin, ap = mk.call("Admin")
root.account_users.create!(user: admin)
sub_account = root.sub_accounts.create!(name: "W31 sub")
term = root.enrollment_terms.create!(name: "W31 term", start_at: Time.zone.parse("2026-08-01"), end_at: Time.zone.parse("2027-06-01"))

gps = root.grading_period_groups.create!(title: "W31 periods")
gps.enrollment_terms << term
gps.grading_periods.create!(title: "W31 P1", start_date: Time.zone.parse("2026-08-01"), end_date: Time.zone.parse("2026-12-31"))
gps.grading_periods.create!(title: "W31 P2", start_date: Time.zone.parse("2027-01-01"), end_date: Time.zone.parse("2027-06-01"))

course = Course.create!(name: "W31 API", course_code: "W31", account: root, enrollment_term: term,
                        workflow_state: "available", sis_source_id: "sis_w31course", time_zone: "America/Denver",
                        start_at: Time.zone.parse("2026-08-15"), conclude_at: Time.zone.parse("2027-05-30"))
section = course.default_section
section2 = course.course_sections.create!(name: "W31 section 2", sis_source_id: "sis_w31sec2")
course.enroll_teacher(teacher, enrollment_state: "active")
se = course.enroll_student(student, enrollment_state: "active")
course.enroll_student(student2, enrollment_state: "active", section: section2)
course.enroll_ta(ta, enrollment_state: "active")
course.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active", associated_user_id: student.id)
course2 = Course.create!(name: "W31 second", course_code: "W31B", account: sub_account, workflow_state: "available")
course2.enroll_student(student, enrollment_state: "active")
course2.enroll_teacher(teacher, enrollment_state: "active")

ag = course.assignment_groups.create!(name: "W31 homework", group_weight: 60)
ag2 = course.assignment_groups.create!(name: "W31 exams", group_weight: 40)
due = Time.zone.parse("2026-12-20T18:00:00Z")
a = course.assignments.create!(title: "W31 essay", assignment_group: ag, points_possible: 10, submission_types: "online_text_entry",
                               workflow_state: "published", due_at: due, description: "<p>Write <b>it</b></p>")
a2 = course.assignments.create!(title: "W31 upload", assignment_group: ag2, points_possible: 5, submission_types: "online_upload",
                                workflow_state: "published", due_at: Time.zone.parse("2026-12-10T18:00:00Z"))
a3 = course.assignments.create!(title: "W31 unpublished", assignment_group: ag, points_possible: 1, workflow_state: "unpublished")
a2.assignment_overrides.create!(set: section2, due_at: Time.zone.parse("2026-12-24T18:00:00Z"), due_at_overridden: true)
sub = a.submit_homework(student, body: "<p>my essay</p>", submitted_at: Time.zone.parse("2026-12-11T10:00:00Z"))
a.grade_student(student, grade: "8", grader: teacher)
sub.reload.add_comment(author: teacher, comment: "nice work")
a.grade_student(student2, grade: "6", grader: teacher)

outcome = course.created_learning_outcomes.create!(title: "W31 outcome", short_description: "W31 outcome",
                                                    description: "<p>desc</p>", calculation_method: "highest")
course.root_outcome_group.add_outcome(outcome)
rubric = course.rubrics.create!(title: "W31 rubric", user: teacher, context: course, points_possible: 10,
                                data: [{ id: "c1", description: "Crit", long_description: "", points: 10,
                                         ratings: [{ id: "r1", description: "Full", points: 10 }, { id: "r2", description: "None", points: 0 }] }])
rubric.associate_with(a, course, purpose: "grading", use_for_grading: true)

topic = course.discussion_topics.create!(title: "W31 topic", message: "<p>talk</p>", user: teacher, workflow_state: "active")
topic.discussion_entries.create!(message: "<p>student root</p>", user: student)
ann = course.announcements.create!(title: "W31 announcement", message: "<p>hello</p>", user: teacher)
page = course.wiki_pages.create!(title: "W31 Page", body: "<p>page body</p>", user: teacher, workflow_state: "active")
front = course.wiki_pages.create!(title: "W31 Front", body: "<p>front</p>", user: teacher, workflow_state: "active")
front.set_as_front_page!

quiz = course.quizzes.create!(title: "W31 quiz", quiz_type: "assignment", points_possible: 2, due_at: due)
quiz.quiz_questions.create!(question_data: { question_name: "Q1", question_type: "true_false_question", points_possible: 2,
                                             question_text: "true?", answers: [{ text: "True", weight: 100 }, { text: "False", weight: 0 }] })
quiz.generate_quiz_data
quiz.published_at = Time.zone.now
quiz.workflow_state = "available"
quiz.save!

mod = course.context_modules.create!(name: "W31 module", position: 1)
mi_a = mod.add_item(type: "assignment", id: a.id)
mod.add_item(type: "wiki_page", id: page.id)
mod.add_item(type: "discussion_topic", id: topic.id)
mod.add_item(type: "context_module_sub_header", title: "W31 header")
mod.add_item(type: "external_url", url: "http://example.com/w31", title: "W31 link")
mod2 = course.context_modules.create!(name: "W31 module 2", position: 2, unlock_at: Time.zone.parse("2026-12-30T00:00:00Z"))
mod2.add_item(type: "quiz", id: quiz.id)

root_folder = Folder.root_folders(course).first
sub_folder = root_folder.sub_folders.create!(name: "W31 docs", context: course)
att = Attachment.create!(context: course, folder: sub_folder, filename: "w31.txt", display_name: "w31.txt",
                         uploaded_data: StringIO.new("w31 file body\n"), content_type: "text/plain")
user_root = Folder.root_folders(student).first

gc = course.group_categories.create!(name: "W31 projects")
group = gc.groups.create!(name: "W31 group A", context: course)
group.add_user(student, "accepted")
group.add_user(student2, "accepted")
gc.groups.create!(name: "W31 group B", context: course)
group_root = Folder.root_folders(group).first

ev = course.calendar_events.create!(title: "W31 event", start_at: Time.zone.parse("2026-12-15T15:00:00Z"),
                                    end_at: Time.zone.parse("2026-12-15T16:00:00Z"), description: "<p>ev</p>")
apg = AppointmentGroup.create!(title: "W31 office hours", contexts: [course],
                               new_appointments: [[Time.zone.parse("2026-12-16T15:00:00Z"), Time.zone.parse("2026-12-16T16:00:00Z")]])
apg.publish!
note = PlannerNote.create!(user: student, course:, title: "W31 note", todo_date: Time.zone.parse("2026-12-14T12:00:00Z"))

conv = Conversation.initiate([teacher, student], false)
conv.add_message(teacher, "W31 hello student")
conv.conversation_participants.where(user_id: student.id).update_all(workflow_state: "unread")

col = course.custom_gradebook_columns.create!(title: "W31 notes", position: 1)
col.custom_gradebook_column_data.create!(user_id: student.id, content: "row note")
progress = Progress.create!(context: course, tag: "w31_tag", workflow_state: "completed", completion: 100)

# w32 http-tail: a paced course with its own section and student enrollment
course2.enable_course_paces = true
course2.save!
section3 = course2.course_sections.create!(name: "W31 paced section")
se2 = course2.student_enrollments.find_by!(user_id: student.id)

# A section-only assignment exercises nonempty visibility in the group index.
restricted = course2.assignments.create!(title: "Section only", workflow_state: "published", only_visible_to_overrides: true)
restricted.assignment_overrides.create!(set: se2.course_section)

out = {
  account: root.id, sub_account: sub_account.id, term: term.id, gps: gps.id,
  course: course.id, course2: course2.id, section: section.id, section2: section2.id,
  teacher: teacher.id, student: student.id, student2: student2.id, ta: ta.id, observer: observer.id, admin: admin.id,
  pseudonyms: { teacher: tp.id, student: sp.id, ta: tap.id, observer: op.id, admin: ap.id },
  enrollment: se.id, assignment_group: ag.id, assignment: a.id, assignment2: a2.id, assignment3: a3.id,
  submission: sub.id, outcome: outcome.id, outcome_group: course.root_outcome_group.id, rubric: rubric.id,
  topic: topic.id, announcement: ann.id, page: page.url, front_page: front.url, quiz: quiz.id,
  module: mod.id, module2: mod2.id, module_item: mi_a.id,
  folder: root_folder.id, sub_folder: sub_folder.id, file: att.id, user_folder: user_root.id, group_folder: group_root.id,
  group_category: gc.id, group: group.id, calendar_event: ev.id, appointment_group: apg.id, planner_note: note.id,
  conversation: conv.id, custom_column: col.id, progress: progress.id,
  section3: section3.id, enrollment2: se2.id
}
File.write(ARGV[0], JSON.pretty_generate(out))
puts out.to_json
