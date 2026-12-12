# frozen_string_literal: true

# Use a copy of paths.rb's fixture. Exercise a real second page, including
# the extra writes and reordered submissions of moderated assignments.
require "json"
seed = JSON.parse(File.read(ARGV.fetch(0)))
course = Course.find(seed.fetch("modules_course"))
teacher = Pseudonym.find(seed.fetch("teacher_pid")).user
student = User.find(seed.fetch("student_id"))
a = course.assignments.create!(name: "Feedback", submission_types: "online_text_entry", points_possible: 5)
a.publish! unless a.published?
sub = a.submit_homework(student, submission_type: "online_text_entry", body: "First", submitted_at: 2.days.ago)
sub = a.submit_homework(student, submission_type: "online_text_entry", body: "Second", submitted_at: 1.day.ago)
sub.add_comment(author: teacher, comment: "Teacher feedback", attempt: 2)
sub.add_comment(author: student, comment: "My comment", attempt: 2)
sub.add_comment(author: teacher, comment: "A draft", attempt: 2, draft_comment: true)
sub.add_comment(author: teacher, comment: "Previous attempt", attempt: 1)
sub.submission_comments.where(comment: "Teacher feedback").update_all(hidden: false)
sub.update_columns(posted_at: Time.now.utc)
seed.merge!(feedback: a.id, submission: sub.id, grader_id: teacher.id)
100.times do |i|
  item = course.assignments.create!(name: "Page #{i}", workflow_state: "published", points_possible: 5)
  item.find_or_create_submission(student)
end
a.update_columns(moderated_grading: true, grader_count: 1, final_grader_id: teacher.id)
File.write(ARGV.fetch(0), JSON.generate(seed))
