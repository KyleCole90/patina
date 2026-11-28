# Seeds canvas_test_$SLOT: legacy turnitin_data on submissions, and quiz
# submissions for preview_url's quiz_submission_version. Prints one JSON line.
require "json"
root = Account.default
tag = SecureRandom.hex(4)
def mk(root, name, tag)
  u = User.create!(name:, short_name: name.split.first, workflow_state: "registered")
  [u, root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}").id]
end
teacher, tt = mk(root, "Tess Teacher", tag)
s1, t1 = mk(root, "Sam One", tag)
s2, t2 = mk(root, "Sue Two", tag)
course = root.courses.create!(name: "TII #{tag}", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
[s1, s2].each { |s| course.enroll_student(s, enrollment_state: "active") }
a1 = course.assignments.create!(name: "A1", points_possible: 10, submission_types: "online_text_entry,online_upload", turnitin_enabled: true)
sub1 = a1.submit_homework(s1, submission_type: "online_text_entry", body: "asdf")
sub1.update_attribute :turnitin_data, {
  :last_processed_attempt => 1,
  "submission_#{sub1.id}": { similarity_score: 0.0, web_overlap: 0.0, state: "none" },
  "attachment_504177" => { web_overlap: 73, error: true, state: "failure", similarity_score: 100, object_id: "123345",
                           view_report_url: "/courses/#{course.id}/x" },
}
sub2 = a1.submit_homework(s2, submission_type: "online_text_entry", body: "qwer")
sub2.update_attribute :turnitin_data, { webhook_info: { "a" => 1 }, :provider => "turnitin" }
# after_grading visibility: students see it only once graded
a2 = course.assignments.create!(name: "A2", points_possible: 10, submission_types: "online_text_entry", turnitin_enabled: true,
                                turnitin_settings: { originality_report_visibility: "after_grading" })
sub3 = a2.submit_homework(s1, submission_type: "online_text_entry", body: "zz")
sub3.update_attribute :turnitin_data, { "submission_#{sub3.id}" => { similarity_score: 5.5, state: "acceptable", status: "scored" } }
sub4 = a2.submit_homework(s2, submission_type: "online_text_entry", body: "yy")
sub4.update_attribute :turnitin_data, { "submission_#{sub4.id}" => { similarity_score: 7, state: "acceptable" } }
a2.grade_student(s2, grade: 5, grader: teacher)
# VeriCite: data in turnitin_data with a provider, on a vericite-enabled assignment
a3 = course.assignments.create!(name: "VC", points_possible: 10, submission_types: "online_text_entry", vericite_enabled: true)
v1 = a3.submit_homework(s1, submission_type: "online_text_entry", body: "vc")
v1.update_column(:turnitin_data, { :last_processed_attempt => 1, "attachment_504177" => { web_overlap: 73, state: "failure", similarity_score: 100, object_id: "123345" }, :provider => "vericite" })
v2 = a3.submit_homework(s2, submission_type: "online_text_entry", body: "vc2")
v2.update_column(:turnitin_data, { "submission_#{v2.id}" => { similarity_score: 3 }, "provider" => "vericite" })
# quiz: two attempts, then a third started but unfinished
q = course.quizzes.create!(title: "Q", quiz_type: "assignment", allowed_attempts: 3)
q.quiz_questions.create!(question_data: { name: "q1", points_possible: 2, question_type: "essay_question", question_text: "why" })
q.generate_quiz_data
q.workflow_state = "available"
q.save!
2.times { Quizzes::SubmissionGrader.new(q.generate_submission(s1)).grade_submission }
q.generate_submission(s1)
Quizzes::SubmissionGrader.new(q.generate_submission(s2)).grade_submission
puts({ course: course.id, a1: a1.id, a2: a2.id, a3: a3.id, quiz: q.id, qa: q.assignment_id, s1: s1.id, s2: s2.id,
       qs1: q.quiz_submissions.find_by(user: s1).id, teacher: tt, t1:, t2: }.to_json)
