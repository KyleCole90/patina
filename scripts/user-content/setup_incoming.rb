# frozen_string_literal: true

# Fixtures for the process_incoming diff: a course, a teacher, and files in
# course, group and user contexts.
require "json"

Rails.cache.clear
root = Account.default
ts = Time.now.to_i
teacher = User.create!(name: "IT")
tp = teacher.pseudonyms.create!(unique_id: "it-#{ts}@example.com", account: root)
course = root.courses.create!(name: "I", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
group = course.groups.create!(name: "ig")
mk = ->(ctx) { Attachment.create!(context: ctx, filename: "f.png", content_type: "image/png", uploaded_data: StringIO.new("x")) }
outsider = User.create!(name: "IO")
op = outsider.pseudonyms.create!(unique_id: "io-#{ts}@example.com", account: root)
admin = User.create!(name: "IA")
ap = admin.pseudonyms.create!(unique_id: "ia-#{ts}@example.com", account: root)
root.account_users.create!(user: admin)
group.add_user(teacher)
att = mk.call(course)
quiz = course.quizzes.create!(title: "Q")
qq = quiz.quiz_questions.create!(saving_user: teacher, question_data: { question_type: "multiple_choice_question", name: "q",
  question_text: %(<p><img src="/courses/#{course.id}/files/#{att.id}/download?verifier=x"><a href="/help">h</a></p>),
  answers: [{ id: 1, text: "a", html: %(<a href="/courses/#{course.id}/files/#{att.id}/preview">a</a>), weight: 100 }] })
puts JSON.generate(course_id: course.id, group_id: group.id, root_id: root.id, quiz_id: quiz.id, qq_id: qq.id, teacher_id: teacher.id, att_id: att.id,
                   group_att_id: mk.call(group).id, user_att_id: mk.call(teacher).id,
                   users: { teacher: tp.id, admin: ap.id, outsider: op.id })
