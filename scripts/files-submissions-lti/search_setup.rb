# frozen_string_literal: true
# Fixture for GET /courses/:id/search (SmartSearchController#show), wave 15.
require "json"
account = Account.default
def mk(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account: Account.default)
  [u, p]
end
on = Course.create!(name: "Search <On>", account:)
on.offer!
on.enable_feature!(:smart_search)
off = Course.create!(name: "Search Off", account:)
off.offer!
unpub = Course.create!(name: "Search Unpub", account:)
teacher, teacher_p = mk("Search Teacher")
student, student_p = mk("Search Student")
_other, other_p = mk("Search Other")
on.enroll_teacher(teacher, enrollment_state: "active")
on.enroll_student(student, enrollment_state: "active")
off.enroll_teacher(teacher, enrollment_state: "active")
unpub.enroll_student(student, enrollment_state: "active")
pages = [
  ["teacher on", "/courses/#{on.id}/search", "teacher", 401],
  ["student on", "/courses/#{on.id}/search", "student", 401],
  ["teacher off", "/courses/#{off.id}/search", "teacher", 401],
  ["student unpublished", "/courses/#{unpub.id}/search", "student", 401],
  ["other", "/courses/#{on.id}/search", "other", 401],
  ["anon", "/courses/#{on.id}/search", nil, 302],
  ["missing course", "/courses/0/search", "teacher", 404],
]
puts({ teacher_p: teacher_p.id, student_p: student_p.id, other_p: other_p.id, pages: }.to_json)
