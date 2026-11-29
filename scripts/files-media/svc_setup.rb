# frozen_string_literal: true
# Fixture for services_api rce_config / kaltura_session parity (wave 13).
require "json"
account = Account.default
course = Course.create!(name: "SV Course", account:)
course.offer!
def mk(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account: Account.default)
  [u, p]
end
teacher, teacher_p = mk("SV Teacher")
student, student_p = mk("SV Student")
_o, outsider_p = mk("SV Outsider")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
c = course.id
reqs = [
  ["rce no auth", "GET", "/api/v1/services/rce_config", nil],
  ["rce no context", "GET", "/api/v1/services/rce_config", "teacher"],
  ["rce course teacher", "GET", "/api/v1/services/rce_config?course_id=#{c}", "teacher"],
  ["rce course student", "GET", "/api/v1/services/rce_config?course_id=#{c}", "student"],
  ["rce course outsider", "GET", "/api/v1/services/rce_config?course_id=#{c}", "outsider"],
  ["rce course missing", "GET", "/api/v1/services/rce_config?course_id=999999999", "teacher"],
  ["rce user ctx", "GET", "/api/v1/services/rce_config?user_id=#{student.id}", "student"],
  ["rce course token", "GET", "/api/v1/services/rce_config?course_id=#{c}", "token"],
  ["rce no context token", "GET", "/api/v1/services/rce_config", "token"],
  ["kaltura no auth", "POST", "/api/v1/services/kaltura_session", nil],
  ["kaltura student", "POST", "/api/v1/services/kaltura_session", "student"],
]
token = teacher.access_tokens.create!(purpose: "svc").full_token
puts({ token:, teacher_p: teacher_p.id, student_p: student_p.id, outsider_p: outsider_p.id, reqs: }.to_json)
