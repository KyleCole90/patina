# frozen_string_literal: true

# Twin quiz reports with generated CSVs (one also with a progress), for the
# quiz_reports#abort of a generated report.
require "rack/test"
account = Account.default
def twin(account, l)
  c = Course.create!(name: "W12 RA #{l}", account:, workflow_state: "available")
  t = User.create!(name: "RAT #{l}")
  t.pseudonyms.create!(unique_id: "rat_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  c.enroll_teacher(t, enrollment_state: "active")
  q = c.quizzes.create!(title: "RA #{l}")
  q.quiz_questions.create!(question_data: { question_type: "essay_question", points_possible: 1, question_text: "x" })
  q.generate_quiz_data
  q.publish!
  # (`generate_csv`'s attachment, built here from a file: the runner has no
  # root account to infer for a statistics context)
  csv = lambda do |st|
    f = Tempfile.new(["report", ".csv"])
    f.write("a,b\n1,2\n")
    f.flush
    st.build_csv_attachment(content_type: "text/csv", filename: "report.csv", display_name: "report.csv", root_account_id: c.root_account_id,
                            uploaded_data: Rack::Test::UploadedFile.new(f.path, "text/csv")).tap(&:save!)
  end
  plain = q.current_statistics_for("student_analysis")
  csv.call(plain)
  tracked = q.current_statistics_for("item_analysis")
  tracked.build_progress(tag: "Quizzes::QuizStatistics", completion: 100, workflow_state: "completed").save!
  csv.call(tracked)
  { course: c.id, teacher: t.pseudonyms.first.id, quiz: q.id, plain: plain.id, tracked: tracked.id }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
