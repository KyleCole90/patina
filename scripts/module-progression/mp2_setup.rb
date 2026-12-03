# Seeds canvas_test_$SLOT for the module-progression2 gate 1. Per server:
# - a quiz (5 points) in module MQ (min_score 3; module MQ2 needs MQ), with a
#   started quiz submission for each student;
# - a graded topic whose assignment has its own module item (must_submit) in MT;
# - an assignment f (min_score 5) in MF, already submitted by s1 and unposted,
#   for a teacher comment that posts it;
# a teacher, two students, and a student of another course (refused).
require "json"
tag = SecureRandom.hex(4)
root = Account.default
out = { "root_id" => root.id }
%w[rails rust].each do |side|
  course = root.courses.create!(name: "MP2 #{side} #{tag}", workflow_state: "available")
  teacher = User.create!(name: "MP2 Teacher")
  course.enroll_teacher(teacher, enrollment_state: "active")
  s1, s2 = (1..2).map { |i| User.create!(name: "MP2 Student #{i}").tap { |u| course.enroll_student(u, enrollment_state: "active") } }
  q = course.quizzes.create!(title: "MP2 quiz", quiz_type: "assignment", points_possible: 5)
  q.quiz_questions.create!(question_data: { name: "q1", points_possible: 5, question_type: "multiple_choice_question", question_text: "1?",
                                            answers: [{ text: "a", weight: 100 }, { text: "b", weight: 0 }] })
  q.generate_quiz_data
  q.workflow_state = "available"
  q.published_at = Time.now
  q.save!
  mq = course.context_modules.create!(name: "MP2 MQ")
  tq = mq.add_item(type: "quiz", id: q.id)
  mq.completion_requirements = [{ id: tq.id, type: "min_score", min_score: 3 }]
  mq.save!
  page = course.wiki_pages.create!(title: "MP2 page", body: "x")
  mq2 = course.context_modules.create!(name: "MP2 MQ2")
  mq2.add_item(type: "wiki_page", id: page.id)
  mq2.prerequisites = "module_#{mq.id}"
  mq2.save!
  qs1 = q.generate_submission(s1)
  qs2 = q.generate_submission(s2)
  dt = course.discussion_topics.create!(title: "MP2 d", message: "x", workflow_state: "active",
                                       assignment: course.assignments.create!(title: "MP2 d", points_possible: 10, submission_types: "discussion_topic"))
  mt = course.context_modules.create!(name: "MP2 MT")
  ta = mt.add_item(type: "assignment", id: dt.assignment_id)
  ta.update_columns(content_type: "Assignment", content_id: dt.assignment_id) # the assignment's own item
  mt.completion_requirements = [{ id: ta.id, type: "must_submit" }]
  mt.save!
  # ungraded topics for the entry stream item: no reply yet, and a reply two hours ago
  ut = course.discussion_topics.create!(title: "MP2 u", message: "x", workflow_state: "active")
  ut2 = course.discussion_topics.create!(title: "MP2 u2", message: "x", workflow_state: "active")
  ut2.update_columns(last_reply_at: 2.hours.ago)
  f = course.assignments.create!(title: "MP2 f", points_possible: 10, submission_types: "online_text_entry", workflow_state: "published")
  mf = course.context_modules.create!(name: "MP2 MF")
  tf = mf.add_item(type: "assignment", id: f.id)
  mf.completion_requirements = [{ id: tf.id, type: "min_score", min_score: 5 }]
  mf.save!
  f.submit_homework(s1, submission_type: "online_text_entry", body: "x")
  # graded while the policy is manual, then automatic again: graded and unposted
  f.ensure_post_policy(post_manually: true)
  f.grade_student(s1, grade: "7", grader: teacher)
  f.ensure_post_policy(post_manually: false)
  f_s1 = f.submissions.find_by(user: s1)
  other = root.courses.create!(name: "MP2 other #{side} #{tag}", workflow_state: "available")
  x = User.create!(name: "MP2 Stranger")
  other.enroll_student(x, enrollment_state: "active")
  tok = lambda do |u|
    u.pseudonyms.create!(unique_id: "mp2#{u.id}-#{tag}@example.com", account: root) if u.pseudonyms.empty?
    u.access_tokens.create!(purpose: "mp2").full_token
  end
  enr = course.enrollments.to_h { |e| ["enr_#{e.user_id == teacher.id ? 't' : (e.user_id == s1.id ? 's1' : 's2')}", e.id] }
  course.wiki
  subs = q.assignment.submissions.to_h { |sb| ["q_#{sb.user_id == s1.id ? 's1' : 's2'}", sb.id] }
  out[side] = enr.merge(subs).merge({ wiki: course.wiki_id, qag: q.assignment.assignment_group_id, fag: f.assignment_group_id,
                          qq: q.quiz_questions.first.id, dsub: dt.assignment.submissions.find_by(user: s1)&.id, course: course.id, q: q.id, qa: q.assignment_id, mq: mq.id, mq2: mq2.id, tq: tq.id, qs1: qs1.id, qs2: qs2.id,
                          vt1: qs1.validation_token, vt2: qs2.validation_token, dt: dt.id, da: dt.assignment_id, ut: ut.id, ut2: ut2.id, mt: mt.id, ta: ta.id,
                          f: f.id, mf: mf.id, tf: tf.id, f_s1: f_s1.id, page: page.id, sec: course.default_section.id,
                          s1: s1.id, s2: s2.id, t: teacher.id, x: x.id, name: course.name,
                          tt: tok.(teacher), st1: tok.(s1), st2: tok.(s2), xt: tok.(x) }).compact
end
puts JSON.generate(out)
