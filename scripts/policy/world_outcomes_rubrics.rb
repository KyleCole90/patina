# Runs under `rails runner` against canvas_policy_outcomes_rubrics.
# Builds a seeded world covering LearningOutcome, Rubric, RubricAssociation,
# LiveAssessments::Assessment, and LiveAssessments::Result.

SEED = Integer(ENV.fetch("POLICY_SEED", "4242"))
R = Random.new(SEED)
def pick(list) = list[R.rand(list.size)]
def chance(p) = R.rand < p

site_admin = Account.site_admin
default = Account.default
other = Account.create!(name: "Other U")
roots = [default, other]
accounts = roots.dup
3.times do |i|
  accounts << Account.create!(name: "Sub #{i}", parent_account: pick(accounts))
end
[Account.find_by(id: 0), *roots].compact.each(&:manually_created_courses_account)
accounts = Account.where.not(id: [0, site_admin.id]).order(:id).select { |a| roots.include?(a.root_account) }

roles = Role.where(workflow_state: %w[built_in active]).order(:id).to_a
hot = %w[
  manage_outcomes manage_global_outcomes manage_rubrics manage_proficiency_scales
  import_outcomes manage_grades view_all_grades manage_assignments_add manage_assignments_edit
]
override_contexts = [site_admin] + accounts
80.times do
  acct = pick(override_contexts)
  candidates = roles.select { |r| r.root_account_id == acct.root_account.id }
  next if candidates.empty?

  role = pick(candidates)
  perm = pick(hot)
  ro = RoleOverride.find_or_initialize_by(context: acct, role:, permission: perm)
  applies = pick([[true, true], [true, false], [false, true]])
  ro.assign_attributes(enabled: chance(0.55), locked: chance(0.2),
                       applies_to_self: applies[0], applies_to_descendants: applies[1])
  ro.save!
end

users = 14.times.map do |i|
  u = User.create!(name: "User #{i}", workflow_state: "registered")
  u.pseudonyms.create!(unique_id: "u#{i}@example.com", account: i.even? ? default : other,
                       password: "asdfasdf1", password_confirmation: "asdfasdf1")
  u
end

(accounts + [site_admin]).each do |acct|
  acct_roles = roles.select { |r| r.root_account_id == acct.root_account.id && r.account_role? && r.built_in? }
  2.times do
    user, role = pick(users), pick(acct_roles)
    next if acct.account_users.where(user:, role:).exists?

    acct.account_users.create!(user:, role:)
  end
end

courses = 4.times.map do |i|
  c = Course.create!(name: "Course #{i}", account: pick(accounts), workflow_state: i == 3 ? "completed" : "available")
  c.offer! if i < 3
  c
end

enrollment_types = %w[TeacherEnrollment TaEnrollment DesignerEnrollment StudentEnrollment ObserverEnrollment]
courses.each do |c|
  users.sample(6, random: R).each do |u|
    type = pick(enrollment_types)
    c.enroll_user(u, type, enrollment_state: "active")
  end
end

# LearningOutcomes: account, course, and global
accounts.first(2).each_with_index do |a, i|
  LearningOutcome.create!(short_description: "Account Outcome #{i}", context: a)
end
courses.first(2).each_with_index do |c, i|
  LearningOutcome.create!(short_description: "Course Outcome #{i}", context: c)
end
LearningOutcome.create!(short_description: "Global Outcome", context: nil)

# Rubrics + RubricAssociations: 0, 1, 2 grading associations + read_only flag
(accounts.first(2) + courses.first(2)).each_with_index do |ctx, i|
  r = Rubric.create!(title: "Rubric #{i}", context: ctx)
  if i == 1
    r.update_column(:read_only, true)
  end
  if ctx.is_a?(Course)
    a1 = ctx.assignments.create!(title: "A1 #{i}")
    a2 = ctx.assignments.create!(title: "A2 #{i}")
    RubricAssociation.create!(rubric: r, association_object: a1, context: ctx, purpose: "grading")
    if i == 3
      RubricAssociation.create!(rubric: r, association_object: a2, context: ctx, purpose: "grading")
    end
  else
    RubricAssociation.create!(rubric: r, association_object: ctx, context: ctx, purpose: "bookmark")
  end
end

# LiveAssessments + Results
courses.first(2).each_with_index do |c, i|
  la = LiveAssessments::Assessment.create!(context: c, key: "la-#{i}", title: "Live #{i}")
  la.results.create!(user: users.first, assessor: users.last, passed: true, assessed_at: Time.zone.now)
end

puts "Seeded outcomes_rubrics policy world: outcomes=#{LearningOutcome.count} rubrics=#{Rubric.count} assocs=#{RubricAssociation.count} la=#{LiveAssessments::Assessment.count} lar=#{LiveAssessments::Result.count}"
