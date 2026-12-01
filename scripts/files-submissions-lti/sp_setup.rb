# frozen_string_literal: true
# Fixture for eportfolio_entries#submission (submissions/show_preview), wave 15.
require "json"
account = Account.default
def mk(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account: Account.default)
  [u, p]
end
course = Course.create!(name: "Unnamed Course", account:)
course.offer!
student, student_p = mk("SP Student")
teacher, teacher_p = mk("SP Teacher")
_other, other_p = mk("SP Other")
course.enroll_student(student, enrollment_state: "active")
course.enroll_teacher(teacher, enrollment_state: "active")
a = course.assignments.create!(title: "hardest assignment ever", submission_types: "online_url,online_upload")
sub = a.submit_homework(student)
sub.submission_type = "online_url"
sub.save!
a2 = course.assignments.create!(title: "Text <one>", submission_types: "online_text_entry")
sub2 = a2.submit_homework(student, submission_type: "online_text_entry", body: "<p>hello <b>there</b></p>")
a3 = course.assignments.create!(title: "Url one", submission_types: "online_url")
sub3 = a3.submit_homework(student, submission_type: "online_url", url: "http://example.com/x")
a4 = course.assignments.create!(title: "None yet", submission_types: "online_text_entry")
sub4 = a4.find_or_create_submission(student)
ep = Eportfolio.create!(user: student, name: "SP Portfolio")
cat = ep.eportfolio_categories.create!(name: "Home")
entry = ep.eportfolio_entries.create!(eportfolio_category: cat, name: "Entry")
pub = Eportfolio.create!(user: student, name: "Public", public: true)
pcat = pub.eportfolio_categories.create!(name: "Home")
pentry = pub.eportfolio_entries.create!(eportfolio_category: pcat, name: "Entry")
b = "/eportfolios/#{ep.id}/entries/#{entry.id}/submissions"
pb = "/eportfolios/#{pub.id}/entries/#{pentry.id}/submissions"
pages = [
  ["online_url no url", "#{b}/#{sub.id}", "student", 200],
  ["online_text", "#{b}/#{sub2.id}", "student", 200],
  ["online_url", "#{b}/#{sub3.id}", "student", 200],
  ["unsubmitted", "#{b}/#{sub4.id}", "student", 200],
  ["teacher refused", "#{b}/#{sub.id}", "teacher", 401],
  ["other refused", "#{b}/#{sub.id}", "other", 401],
  ["anon", "#{b}/#{sub.id}", nil, 302],
  ["public other", "#{pb}/#{sub.id}", "other", 200],
  ["public anon", "#{pb}/#{sub.id}", nil, 302],
  ["missing sub", "#{b}/0", "student", 404],
]
puts({ student_p: student_p.id, teacher_p: teacher_p.id, other_p: other_p.id, pages: }.to_json)
