# frozen_string_literal: true

# Twin blueprint child quizzes with questions and a group under each kind of
# restriction, for the quiz edit form's locked fields.
account = Account.default
def twin(account, l)
  t = User.create!(name: "BE #{l}")
  tp = t.pseudonyms.create!(unique_id: "be_#{l}_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  master = Course.create!(name: "W12 BE Master #{l}", account:, workflow_state: "available")
  child = Course.create!(name: "W12 BE Child #{l}", account:, workflow_state: "available")
  [master, child].each { |c| c.enroll_teacher(t, enrollment_state: "active") }
  tpl = MasterCourses::MasterTemplate.set_as_master_course(master)
  tpl.child_subscriptions.create!(child_course: child)
  quizzes = [{ content: true, points: true }, { points: true }, { content: true }, nil].map.with_index do |restr, i|
    mq = master.quizzes.create!(title: "MQ#{i} #{l}", quiz_type: "assignment", description: "<p>Read <b>this</b> & that</p>")
    mq.publish!
    tag = tpl.content_tag_for(mq)
    cq = child.quizzes.create!(title: "CQ#{i} <#{l}>", quiz_type: "assignment", migration_id: tag.migration_id,
                               description: "<p>Read <b>this</b> & that</p>")
    cq.quiz_questions.create!(position: 1, question_data: { question_name: "Q1", question_type: "multiple_choice_question", points_possible: 2,
                                                            question_text: "<p>Pick</p>", answers: [{ id: 1, text: "A", weight: 100 }, { id: 2, text: "B", weight: 0 }] })
    g = cq.quiz_groups.create!(name: "G1", pick_count: 1, question_points: 3, position: 2)
    cq.quiz_questions.create!(quiz_group: g, question_data: { question_name: "GQ", question_type: "true_false_question", points_possible: 3,
                                                              question_text: "<p>True?</p>", answers: [{ id: 3, text: "True", weight: 100 }, { id: 4, text: "False", weight: 0 }] })
    cq.generate_quiz_data
    cq.publish!
    tag.update!(restrictions: restr) if restr
    cq.id
  end
  { teacher: tp.id, child: child.id, quizzes: }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
