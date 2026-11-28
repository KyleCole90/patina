# frozen_string_literal: true

# Twin courses whose quizzes sit in modules with module-level overrides,
# for the teacher quizzes#show dates table.
account = Account.default
def mk(account, n)
  u = User.create!(name: n)
  u.pseudonyms.create!(unique_id: "#{n.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  u
end

def ovs(obj, s, params = {})
  so = obj.assignment_overrides.create!(set_type: "ADHOC", **params)
  so.assignment_override_students.create!(user: s[:students][0])
  so.assignment_override_students.create!(user: s[:students][1])
  s[:sections].each { |sec| obj.assignment_overrides.create!(set_type: "CourseSection", set_id: sec.id, **params) }
  s[:groups].each { |g| obj.assignment_overrides.create!(set_type: "Group", set_id: g.id, **params) } if s[:groups]
end

def twin(account, l)
  c = Course.create!(name: "W12 ModDates #{l}", account:, workflow_state: "available")
  t = mk(account, "MT #{l}")
  c.enroll_teacher(t, enrollment_state: "active")
  secs = [c.course_sections.create!(name: "Section Alpha"), c.course_sections.create!(name: "Section Beta")]
  studs = (0..2).map { |i| mk(account, "MS#{i} #{l}") }
  studs.each_with_index { |s, i| c.enroll_student(s, enrollment_state: "active", section: secs[i % 2]) }
  cat = c.group_categories.create!(name: "Cat #{l}")
  groups = [cat.groups.create!(name: "Course Group A", context: c), cat.groups.create!(name: "Course Group B", context: c)]
  d = { due_at: Time.zone.parse("2024-04-15 00:00"), unlock_at: Time.zone.parse("2024-04-10 00:00"), lock_at: Time.zone.parse("2024-04-20 23:59") }
  quizzes = {}
  %w[inherit precedence mixed].each do |k|
    q = c.quizzes.create!(title: "MD #{k} #{l}", quiz_type: "assignment", **d, only_visible_to_overrides: k == "inherit")
    q.quiz_questions.create!(question_data: { question_type: "essay_question", points_possible: 1, question_text: "x" })
    q.generate_quiz_data
    q.publish!
    m = c.context_modules.create!(name: "Module #{k}")
    m.add_item(type: "quiz", id: q.id)
    s = { students: studs, sections: secs, groups: }
    case k
    when "inherit"
      ovs(m, s)
    when "precedence"
      q.assignment.update!(group_category: cat)
      ovs(m, s)
      ovs(q.reload.assignment, s, { due_at: d[:due_at], due_at_overridden: true, unlock_at: d[:unlock_at], unlock_at_overridden: true,
                                    lock_at: d[:lock_at], lock_at_overridden: true })
    when "mixed"
      ovs(m, { students: studs, sections: [secs[0]] })
      so = q.assignment.assignment_overrides.create!(set_type: "ADHOC", due_at: d[:due_at], due_at_overridden: true)
      so.assignment_override_students.create!(user: studs[0])
    end
    quizzes[k] = q.id
  end
  { course: c.id, teacher: t.pseudonyms.first.id, quizzes: }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
