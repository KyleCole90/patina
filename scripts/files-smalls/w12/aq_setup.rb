# frozen_string_literal: true
# Fixture for files api_show on assessment question attachments (wave 12).
require "json"
def mk(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account: Account.default)
  [u, p]
end
teacher, teacher_p = mk("AQ Teacher")
student, student_p = mk("AQ Student")
_o, outsider_p = mk("AQ Outsider")
c = Course.create!(name: "AQ Course")
c.offer!
c.enroll_teacher(teacher, enrollment_state: "active")
c.enroll_student(student, enrollment_state: "active")
bank = c.assessment_question_banks.create!(title: "bank")
q = bank.assessment_questions.create!(question_data: { "name" => "q", "question_type" => "essay_question", "question_text" => "x" })
att = Attachment.create!(context: q, filename: "a.png", display_name: "a.png", content_type: "image/png", uploaded_data: StringIO.new("x"))
puts({ teacher_p: teacher_p.id, student_p: student_p.id, outsider_p: outsider_p.id, att: att.id }.to_json)
