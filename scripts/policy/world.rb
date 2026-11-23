# Runs under `rails runner` against canvas_policy_test (see world.sh). Builds a
# seeded random permission world: accounts with sub-accounts, custom roles,
# role overrides at several levels, admins, courses in every workflow state,
# and enrollments of every type and state, including date-dependent ones.
# Same seed, same rows (ids included, since the database starts empty).

SEED = Integer(ENV.fetch("POLICY_SEED", "4242"))
R = Random.new(SEED)
def pick(list) = list.empty? ? raise("empty pick at #{caller(1..1).first}") : list[R.rand(list.size)]
def chance(p) = R.rand < p
def days(n) = Time.zone.now + n.days

begin
  site_admin = Account.site_admin
  default = Account.default
  other = Account.create!(name: "Other U")
  roots = [default, other]

  # sub-account trees, up to three levels deep; one deleted
  accounts = roots.dup
  10.times do |i|
    parent = pick(accounts)
    accounts << Account.create!(name: "Sub #{i}", parent_account: parent)
  end
  deleted_account = Account.create!(name: "Gone", parent_account: accounts[2])
  deleted_account.destroy
  [Account.find_by(id: 0), *roots].compact.each(&:manually_created_courses_account) # created now, so recording never does
  accounts = Account.where.not(id: [0, site_admin.id]).order(:id).select { |a| roots.include?(a.root_account) }

  # root settings the policies read
  default.settings[:users_can_edit_name] = false
  default.settings[:restrict_grading_scheme_editing_to_admins] = true
  default.settings[:mfa_settings] = :optional
  other.settings[:teachers_can_create_courses] = true
  other.settings[:students_can_create_courses] = true
  other.settings[:prevent_course_availability_editing_by_teachers] = true
  other.settings[:admins_can_view_notifications] = true
  other.settings[:mfa_settings] = :required_for_admins
  roots.each(&:save!)
  accounts.each(&:reload)
  accounts[3].update!(settings: accounts[3].settings.merge(allow_assign_to_differentiation_tags: { value: false, locked: true }))
  accounts[4].update!(settings: accounts[4].settings.merge(allow_assign_to_differentiation_tags: { value: true, locked: false }))
  accounts.select { |a| chance(0.3) }.each { |a| a.update!(account_calendar_visible: false) }

  %i[temporary_enrollments course_navigation_and_feature_options_permissions].each do |flag|
    pick(roots).enable_feature!(flag)
  rescue => e
    warn "could not enable #{flag}: #{e.message}"
  end

  # custom roles: account roles and course roles over each base type
  custom = []
  [[default, "AccountMembership"], [accounts[3], "AccountMembership"], [other, "AccountMembership"],
   [default, "TeacherEnrollment"], [accounts[4], "StudentEnrollment"], [other, "TaEnrollment"],
   [default, "ObserverEnrollment"], [default, "DesignerEnrollment"], [accounts[5], "TeacherEnrollment"]].each_with_index do |(acct, base), i|
    custom << acct.roles.create!(name: "Custom #{base} #{i}", base_role_type: base)
  end
  custom.last.deactivate!
  roles = Role.where(workflow_state: %w[built_in active inactive]).order(:id).to_a

  # role overrides: biased toward permissions the fixed rules read
  hot = %w[manage_courses_admin read_roster manage_grades read_course_content manage_courses_delete
           manage_courses_reset manage_user_logins view_statistics read_reports manage_students read_sis
           manage_sis view_all_grades read_email_addresses view_user_logins manage_course_content_add
           manage_course_content_edit manage_courses_add reset_any_mfa moderate_user_content view_notifications
           read_messages manage_account_calendar_visibility view_user_generated_access_tokens
           generate_observer_pairing_code manage_account_memberships become_user import_sis
           manage_course_feature_options manage_course_navigation manage_course_details send_messages
           read_forum view_analytics post_to_forum manage_admin_users]
  all_perms = RoleOverride.permissions.keys.map(&:to_s)
  override_contexts = [site_admin] + accounts
  400.times do
    acct = pick(override_contexts)
    root_id = acct.root_account.id
    candidates = roles.select { |r| r.root_account_id == root_id }
    abort "no roles for root #{root_id}: #{roles.map(&:root_account_id).tally}" if candidates.empty?
    role = pick(candidates)

    perm = chance(0.6) ? pick(hot) : pick(all_perms)
    ro = RoleOverride.find_or_initialize_by(context: acct, role:, permission: perm)
    applies = pick([[true, true], [true, true], [true, false], [false, true]])
    ro.assign_attributes(enabled: chance(0.55), locked: chance(0.2),
                         applies_to_self: applies[0], applies_to_descendants: applies[1])
    ro.save!
  end

  # users, some deleted, with pseudonyms in one or both roots
  users = 48.times.map { |i| User.create!(name: "User #{i}", workflow_state: "registered") }
  users.each_with_index do |u, i|
    homes = pick([[default], [default], [other], [default, other], []])
    homes.each do |root|
      p = u.pseudonyms.create!(unique_id: "u#{i}@#{root.id}.example", account: root,
                               password: "asdfasdf1", password_confirmation: "asdfasdf1")
      p.update!(sis_user_id: "sis#{i}-#{root.id}") if chance(0.2)
      p.destroy if chance(0.1)
    end
  end

  # admins, on every level, including site admin, some deleted
  (accounts + [site_admin]).each do |acct|
    root_id = acct.root_account.id
    acct_roles = roles.select { |r| r.root_account_id == root_id && r.account_role? && (r.built_in? || acct.valid_role?(r)) }
    R.rand(0..4).times do
      user, role = pick(users), pick(acct_roles)
      next if acct.account_users.where(user:, role:).exists?

      au = acct.account_users.create!(user:, role:)
      au.destroy if chance(0.12)
    end
  end
  site_admin.account_users.find_or_create_by!(user: users[0], role: Role.get_built_in_role("AccountAdmin", root_account_id: site_admin.id))

  # terms: past, current, future per root
  terms = roots.flat_map do |root|
    [root.default_enrollment_term,
     root.enrollment_terms.create!(name: "Past", start_at: days(-200), end_at: days(-20)),
     root.enrollment_terms.create!(name: "Now", start_at: days(-30), end_at: days(60)),
     root.enrollment_terms.create!(name: "Future", start_at: days(30), end_at: days(200))]
  end

  # courses in every workflow state, with date and visibility variety
  courses = 34.times.map do |i|
    acct = pick(accounts.reject(&:deleted?))
    term = pick(terms.select { |t| t.root_account_id == acct.root_account.id })
    c = acct.courses.create!(name: "Course #{i}", enrollment_term: term)
    c.is_public = true if chance(0.15)
    c.is_public_to_auth_users = true if chance(0.15)
    c.public_syllabus = true if chance(0.15)
    c.public_syllabus_to_auth = true if chance(0.15)
    c.files_visibility = pick(%w[course institution public inherit]) if chance(0.3)
    c.sis_source_id = "csis#{i}" if chance(0.2)
    if chance(0.3)
      c.restrict_enrollments_to_course_dates = true
      c.start_at, c.conclude_at = pick([[-100, -5], [-10, 40], [10, 120], [-100, 120]]).map { |d| days(d) }
    end
    c.save!
    c
  end

  # enrollments of every type and state; dates make pending/completed-by-date
  types = %w[StudentEnrollment StudentEnrollment StudentEnrollment TeacherEnrollment TaEnrollment
             DesignerEnrollment ObserverEnrollment]
  states = %w[active active active active invited invited creation_pending completed inactive rejected deleted]
  courses.each do |c|
    chain_ids = c.account.account_chain.map(&:id)
    pool = users.sample(R.rand(4..12), random: R)
    pool.each do |u|
      type = pick(types)
      base_roles = roles.select do |r|
        r.base_role_type == type && r.root_account_id == c.root_account_id &&
          (r.built_in? || chain_ids.include?(r.account_id))
      end
      role = pick(base_roles)
      opts = { enrollment_state: "active", role:, allow_multiple_enrollments: true }
      opts[:start_at], opts[:end_at] = pick([[days(10), days(90)], [days(-90), days(-10)], [days(-10), days(10)]]) if chance(0.2)
      if type == "ObserverEnrollment" && chance(0.7)
        student = c.student_enrollments.where.not(user_id: u.id).first&.user
        opts[:associated_user_id] = student&.id
      end
      e = c.enroll_user(u, type, **opts)
      state = pick(states)
      e.update_column(:workflow_state, state) unless state == "active"
    end
  end
  courses.first(3).each(&:student_view_student)

  # course workflow states (after enrolling, so enroll_user saw a live course)
  courses.each_with_index do |c, i|
    ws = %w[available available available available completed created claimed deleted][i % 8]
    c.update_column(:workflow_state, ws)
  end
  courses.select { chance(0.1) }.each { |c| c.update_column(:template, true) if c.workflow_state != "deleted" }

  users.select { chance(0.08) }.each { |u| u.update_column(:workflow_state, "deleted") }

  # observer links outside enrollments
  8.times do
    student, observer = users.sample(2, random: R)
    UserObservationLink.create_or_restore(student:, observer:, root_account: pick(roots))
  end

  User.update_account_associations(User.pluck(:id))
end

# stored enrollment states, recomputed for the final course and date data
EnrollmentState.force_recalculation(Enrollment.pluck(:id))
Enrollment.find_each { |e| e.enrollment_state.ensure_current_state }
counts = { accounts: Account.count, roles: Role.count, role_overrides: RoleOverride.count,
           account_users: AccountUser.count, users: User.count, courses: Course.count,
           enrollments: Enrollment.count }
puts counts.inspect
puts EnrollmentState.group(:state).count.inspect
