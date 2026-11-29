# frozen_string_literal: true

# Twin courses whose quiz has a differentiation tag override (and a
# collaborative group the student is also in), for a student's quiz assignment_overrides.
account = Account.default
def twin(account, l, allow)
  sub = account.sub_accounts.create!(name: "W12 DT #{l} #{allow}")
  sub.settings[:allow_assign_to_differentiation_tags] = { value: true }
  sub.save!
  c = Course.create!(name: "W12 DT #{l}", account: sub, workflow_state: "available")
  s = User.create!(name: "DTS #{l}")
  sp = s.pseudonyms.create!(unique_id: "dts_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  c.enroll_student(s, enrollment_state: "active")
  tag_cat = c.group_categories.create!(name: "Tags", non_collaborative: true)
  tag = c.groups.create!(name: "Tag 1", group_category: tag_cat, non_collaborative: true)
  tag.add_user(s, "accepted")
  cat = c.group_categories.create!(name: "Projects")
  grp = c.groups.create!(name: "Team", group_category: cat)
  grp.add_user(s, "accepted")
  q = c.quizzes.create!(title: "DT #{l}", due_at: 2.days.from_now.change(usec: 0))
  q.publish!
  q.assignment_overrides.create!(set: tag, due_at: 5.days.from_now.change(usec: 0), due_at_overridden: true)
  # the "not allowed" twin turns the setting off once the override exists
  sub.settings[:allow_assign_to_differentiation_tags] = { value: allow }
  sub.save!
  { course: c.id, quiz: q.id, student: sp.id }
end
puts "SEED" + JSON.generate({ rails: [twin(account, "R", true), twin(account, "R", false)], rust: [twin(account, "S", true), twin(account, "S", false)] })
