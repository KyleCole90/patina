# frozen_string_literal: true

# Twin quizzes regraded after a student's attempt (one question flipped to
# the other answer, one regraded without changing the score), for the show
# page's regrade banners and the results' regraded scores.
account = Account.default
def mk(account, n)
  u = User.create!(name: n)
  u.pseudonyms.create!(unique_id: "#{n.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  u
end

def twin(account, l)
  c = Course.create!(name: "W12 Regrade #{l}", account:, workflow_state: "available")
  t = mk(account, "RGT #{l}")
  c.enroll_teacher(t, enrollment_state: "active")
  studs = [mk(account, "RGS1 #{l}"), mk(account, "RGS2 #{l}")]
  studs.each { |s| c.enroll_student(s, enrollment_state: "active") }
  q = c.quizzes.create!(title: "Regrade #{l}", quiz_type: "assignment")
  2.times do |i|
    q.quiz_questions.create!(position: i + 1, question_data: { question_name: "Q#{i}", question_type: "multiple_choice_question", points_possible: 1,
                                                               question_text: "<p>Pick #{i}</p>",
                                                               answers: [{ id: 10 + (i * 10), text: "A", weight: 100 }, { id: 11 + (i * 10), text: "B", weight: 0 }] })
  end
  q.generate_quiz_data
  q.publish!
  qq = q.quiz_questions.order(:position).to_a
  subs = studs.map do |s|
    qs = q.generate_submission(s)
    qs.submission_data = { "question_#{qq[0].id}" => qq[0].question_data[:answers][0][:id].to_s, "question_#{qq[1].id}" => qq[1].question_data[:answers][1][:id].to_s }
    qs.save!
    Quizzes::SubmissionGrader.new(qs).grade_submission
    qs
  end
  # flip question 0's correct answer; question 1 regraded to full credit for everyone
  [[qq[0], "current_correct_only", true], [qq[1], "full_credit", false]].each do |question, option, flip|
    data = question.question_data.to_hash
    data["regrade_option"] = option
    if flip
      data["answers"][0]["weight"] = 0
      data["answers"][1]["weight"] = 100.0
    end
    data["regrade_user"] = t
    question.question_data = data
    question.save!
  end
  q.with_versioning do
    q.generate_quiz_data
    q.save!
  end
  { course: c.id, quiz: q.id, students: studs.map { |s| s.pseudonyms.first.id }, teacher: t.pseudonyms.first.id }
end
seed = { rails: twin(account, "R"), rust: twin(account, "S") }
# `run_jobs`: the regrade runs in a job
Delayed::Job.where("created_at > ?", 5.minutes.ago).order(:id).each do |j|
  j.invoke_job
rescue => e
  warn "job #{j.tag}: #{e.message}"
ensure
  j.destroy
end
puts "SEED" + JSON.generate(seed)
