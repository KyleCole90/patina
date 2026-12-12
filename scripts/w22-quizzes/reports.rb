# frozen_string_literal: true

root = Account.default
course = Course.create!(name: "Quiz reports", account: root, workflow_state: "available")
out = { root: root.id, course: course.id }
users = {}
%i[t s o].each do |role|
  user = users[role] = User.create!(name: "Reporter #{role}", workflow_state: "registered")
  out[:"#{role}_p"] = user.pseudonyms.create!(unique_id: "#{SecureRandom.hex(10)}@example.com", account: root).id
  course.enroll_teacher(user, enrollment_state: "active") if role == :t
  course.enroll_student(user, enrollment_state: "active") if role == :s
end
%w[plain shared broken].each do |name|
  quiz = course.quizzes.create!(title: name, quiz_type: "assignment")
  quiz.publish!
  report = quiz.quiz_statistics.create!(report_type: "student_analysis")
  body = "name,score\n#{SecureRandom.hex(10)},20\n"
  csv = Tempfile.create(["report", ".csv"]) do |file|
    file.write(body)
    file.flush
    Attachment.create!(context: users[:s], uploaded_data: Rack::Test::UploadedFile.new(file.path, "text/csv"),
                       content_type: "text/csv", filename: "report-#{name}.csv", display_name: "#{name} Report.csv")
  end
  csv.update_columns(context_type: "Quizzes::QuizStatistics", context_id: report.id)
  raise "missing report file" unless File.binread(csv.full_filename) == body
  copies = []
  unless name == "plain"
    [course, users[:t]].each do |context|
      child = csv.clone_for(context)
      child.save!
      child.root_attachment_id = nil
      child["filename"] = csv.filename
      copies << child.full_filename
    end
  end
  csv.update_column(:file_state, "broken") if name == "broken"
  out[name] = { quiz: quiz.id, id: report.id, path: csv.full_filename, body: body, copies: copies }
end
puts out.to_json
