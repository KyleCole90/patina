# frozen_string_literal: true
# Fixtures for the assignments#show grader sidebar download / re-upload form.
require "json"

account = Account.default
tag = "#{Process.pid}_#{rand(100_000)}"
def mk(account, name, key, tag)
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "sru_#{key}_#{tag}@example.com", account:)
  u
end
course = account.courses.create!(name: "SRU Course", workflow_state: "available")
teacher = mk(account, "SRU Teacher", "t", tag)
ta = mk(account, "SRU TA", "ta", tag)
student = mk(account, "SRU Student", "s", tag)
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_ta(ta, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
fresh = course.assignments.create!(title: "Fresh", points_possible: 10, submission_types: "online_text_entry", workflow_state: "published")
fresh.submit_homework(student, submission_type: "online_text_entry", body: "hi")
downloaded = course.assignments.create!(title: "Downloaded", points_possible: 10, submission_types: "online_url,online_upload", workflow_state: "published")
downloaded.submit_homework(student, submission_type: "online_url", url: "http://example.com")
downloaded.update!(submissions_downloads: 1)
puts "SRU_FIXTURES=" + JSON.generate(course: course.id, fresh: fresh.id, downloaded: downloaded.id,
                                     teacher: teacher.pseudonym.id, ta: ta.pseudonym.id, student: student.pseudonym.id)
