# Runs under `rails runner` against canvas_policy_groups (see world_groups.sh).
# Builds a seeded world covering Enrollment, CourseSection, Group, and
# GroupMembership: concluded & inactive enrollments, section-limited privileges,
# temporary enrollments, group categories with unrestricted/restricted self-signup
# and deadlines, student-organized groups, communities, and non-collaborative tags.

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

  accounts = roots.dup
  6.times do |i|
    parent = pick(accounts)
    accounts << Account.create!(name: "Sub #{i}", parent_account: parent)
  end
  deleted_account = Account.create!(name: "Gone", parent_account: accounts[2])
  deleted_account.destroy
  [Account.find_by(id: 0), *roots].compact.each(&:manually_created_courses_account)
  accounts = Account.where.not(id: [0, site_admin.id]).order(:id).select { |a| roots.include?(a.root_account) }

  %i[temporary_enrollments course_navigation_and_feature_options_permissions self_signup_deadline].each do |flag|
    roots.first.enable_feature!(flag)
  rescue => e
    warn "could not enable #{flag}: #{e.message}"
  end
  # Also enable self_signup_deadline on one sub-account of other
  begin
    accounts.find { |a| a.root_account_id == other.id && !a.deleted? }&.enable_feature!(:self_signup_deadline)
  rescue => e
    warn "could not enable self_signup_deadline on sub: #{e.message}"
  end

  # Custom roles
  custom = []
  [[default, "AccountMembership"], [other, "AccountMembership"],
   [default, "TeacherEnrollment"], [default, "StudentEnrollment"],
   [other, "TaEnrollment"], [default, "ObserverEnrollment"]].each_with_index do |(acct, base), i|
    custom << acct.roles.create!(name: "Custom #{base} #{i}", base_role_type: base)
  end
  roles = Role.where(workflow_state: %w[built_in active inactive]).order(:id).to_a

  # Role overrides biased toward permissions our 4 models read
  hot = %w[
    manage_students allow_course_admin_actions read_roster manage_grades view_all_grades
    manage_sections_add manage_sections_edit manage_sections_delete manage_calendar
    manage_groups_add manage_groups_manage manage_groups_delete view_group_pages
    post_to_forum create_forum moderate_forum send_messages send_messages_all
    create_conferences read_sis view_user_logins read_email_addresses read_course_content
    manage_courses_admin manage_tags_add manage_tags_manage manage_tags_delete
  ]
  all_perms = RoleOverride.permissions.keys.map(&:to_s)
  override_contexts = [site_admin] + accounts
  280.times do
    acct = pick(override_contexts)
    root_id = acct.root_account.id
    candidates = roles.select { |r| r.root_account_id == root_id }
    next if candidates.empty?

    role = pick(candidates)
    perm = chance(0.75) ? pick(hot) : pick(all_perms)
    ro = RoleOverride.find_or_initialize_by(context: acct, role:, permission: perm)
    applies = pick([[true, true], [true, true], [true, false], [false, true]])
    ro.assign_attributes(enabled: chance(0.55), locked: chance(0.2),
                         applies_to_self: applies[0], applies_to_descendants: applies[1])
    ro.save!
  end

  # Users (some deleted, some with show_user_services false/nil)
  users = 28.times.map do |i|
    u = User.create!(name: "User #{i}", workflow_state: "registered")
    u.update_column(:show_user_services, false) if i % 4 == 1
    u.update_column(:show_user_services, nil) if i % 9 == 0
    u
  end
  users.each_with_index do |u, i|
    homes = pick([[default], [default], [other], [default, other], []])
    homes.each do |root|
      p = u.pseudonyms.create!(unique_id: "u#{i}@#{root.id}.example", account: root,
                               password: "asdfasdf1", password_confirmation: "asdfasdf1")
      p.destroy if chance(0.1)
    end
  end

  # Account admins
  (accounts + [site_admin]).each do |acct|
    root_id = acct.root_account.id
    acct_roles = roles.select { |r| r.root_account_id == root_id && r.account_role? && (r.built_in? || acct.valid_role?(r)) }
    R.rand(0..3).times do
      user, role = pick(users), pick(acct_roles)
      next if acct.account_users.where(user:, role:).exists?

      au = acct.account_users.create!(user:, role:)
      au.destroy if chance(0.15)
    end
  end
  site_admin.account_users.find_or_create_by!(user: users[0], role: Role.get_built_in_role("AccountAdmin", root_account_id: site_admin.id))

  # Terms
  terms = roots.flat_map do |root|
    [root.default_enrollment_term,
     root.enrollment_terms.create!(name: "Past", start_at: days(-200), end_at: days(-20)),
     root.enrollment_terms.create!(name: "Now", start_at: days(-30), end_at: days(60)),
     root.enrollment_terms.create!(name: "Future", start_at: days(30), end_at: days(200))]
  end

  # Courses with multiple sections
  courses = 14.times.map do |i|
    acct = pick(accounts.reject(&:deleted?))
    term = pick(terms.select { |t| t.root_account_id == acct.root_account.id })
    c = acct.courses.create!(name: "Course #{i}", enrollment_term: term)
    c.is_public = true if chance(0.2)
    c.is_public_to_auth_users = true if chance(0.15)
    c.allow_student_organized_groups = false if i % 3 == 0
    if chance(0.3)
      c.restrict_enrollments_to_course_dates = true
      c.start_at, c.conclude_at = pick([[-100, -5], [-10, 40], [10, 120]]).map { |d| days(d) }
    end
    c.save!
    # Create 2 extra sections (plus default section), occasionally delete one
    s1 = c.course_sections.create!(name: "Sec A #{i}")
    s2 = c.course_sections.create!(name: "Sec B #{i}")
    s2.update_column(:workflow_state, "deleted") if i % 5 == 0
    c
  end

  # Enrollments across sections: concluded, inactive, section-limited, temporary, observers, student view
  types = %w[StudentEnrollment StudentEnrollment StudentEnrollment TeacherEnrollment TaEnrollment
             DesignerEnrollment ObserverEnrollment]
  states = %w[active active active invited creation_pending completed completed inactive inactive rejected deleted]
  courses.each_with_index do |c, ci|
    chain_ids = c.account.account_chain.map(&:id)
    secs = c.course_sections.where(workflow_state: "active").to_a
    pool = users.sample(R.rand(6..10), random: R)
    pool.each_with_index do |u, ui|
      type = pick(types)
      base_roles = roles.select do |r|
        r.base_role_type == type && r.root_account_id == c.root_account_id &&
          (r.built_in? || chain_ids.include?(r.account_id))
      end
      role = pick(base_roles)
      sec = pick(secs)
      opts = {
        enrollment_state: "active",
        role:,
        course_section: sec,
        allow_multiple_enrollments: true,
        limit_privileges_to_course_section: chance(0.35)
      }
      opts[:start_at], opts[:end_at] = pick([[days(10), days(90)], [days(-90), days(-10)], [days(-10), days(10)]]) if chance(0.25)
      if type == "ObserverEnrollment" && chance(0.75)
        student = c.student_enrollments.where.not(user_id: u.id).first&.user
        opts[:associated_user_id] = student&.id
      end
      e = c.enroll_user(u, type, **opts)
      state = pick(states)
      e.update_column(:workflow_state, state) unless state == "active"
      # Mark a few enrollments as temporary
      if ui == 0 && ci % 2 == 0
        e.update_column(:temporary_enrollment_source_user_id, users[1].id)
      end
    end
  end
  courses.first(3).each(&:student_view_student)

  # Course workflow states
  courses.each_with_index do |c, i|
    ws = %w[available available available available completed created claimed deleted][i % 8]
    c.update_column(:workflow_state, ws)
  end

  # Group categories & groups
  groups = []

  # 1. Course-level regular categories with self_signup variations + deadlines
  courses.first(8).each_with_index do |c, i|
    cat = c.group_categories.create!(name: "Cat #{i}")
    case i % 4
    when 0
      cat.update!(self_signup: nil)
    when 1
      cat.update!(self_signup: "enabled", self_signup_end_at: days(10))
    when 2
      cat.update!(self_signup: "enabled", self_signup_end_at: days(-5))
    when 3
      cat.update!(self_signup: "restricted", self_signup_end_at: i < 4 ? days(10) : days(-5))
    end
    2.times do |j|
      g = cat.groups.create!(name: "CourseGrp #{i}-#{j}", context: c, join_level: pick(%w[invitation_only parent_context_auto_join parent_context_request]))
      groups << g
    end
  end

  # 2. Student-organized groups in courses
  courses.first(5).each_with_index do |c, i|
    cat = GroupCategory.student_organized_for(c)
    g = cat.groups.create!(
      name: "StudentOrg #{i}",
      context: c,
      join_level: %w[invitation_only parent_context_auto_join parent_context_request][i % 3]
    )
    groups << g
  end

  # 3. Account-level communities and regular account groups
  [default, other, accounts[2]].each_with_index do |acct, i|
    comm = GroupCategory.communities_for(acct)
    groups << comm.groups.create!(
      name: "Community #{i}",
      context: acct,
      join_level: %w[parent_context_auto_join parent_context_request invitation_only][i % 3]
    )
    reg = acct.group_categories.create!(name: "AcctCat #{i}")
    groups << reg.groups.create!(name: "AcctGrp #{i}", context: acct, join_level: "invitation_only")
  end

  # 4. Non-collaborative (differentiation tag) groups in courses
  courses.first(4).each_with_index do |c, i|
    cat = c.group_categories.create!(name: "TagCat #{i}", non_collaborative: true)
    g = cat.groups.create!(name: "TagGrp #{i}", context: c, non_collaborative: true)
    groups << g
  end

  # Group memberships (accepted, invited, requested, deleted; moderators & leaders)
  gm_states = %w[accepted accepted accepted invited requested deleted]
  groups.each do |g|
    if g.group_category&.restricted_self_signup? && g.context.is_a?(Course)
      sec = g.context.course_sections.where(workflow_state: "active").find { |s| s.student_enrollments.exists? }
      members = sec ? sec.student_enrollments.map(&:user).uniq.sample(R.rand(1..3), random: R) : []
    else
      members = users.sample(R.rand(2..5), random: R)
    end
    members.each_with_index do |u, idx|
      gm = g.group_memberships.create(user: u, workflow_state: "accepted")
      next unless gm.persisted?

      ws = pick(gm_states)
      gm.update_column(:workflow_state, ws) unless ws == "accepted"
      gm.update_column(:moderator, true) if idx == 0 && !g.non_collaborative? && chance(0.5)
      if idx == 1 && !g.non_collaborative? && ws == "accepted" && chance(0.5)
        g.update_column(:leader_id, u.id)
      end
    end
  end

  users.select { chance(0.08) }.each { |u| u.update_column(:workflow_state, "deleted") }

  User.update_account_associations(User.pluck(:id))
end

EnrollmentState.force_recalculation(Enrollment.pluck(:id))
Enrollment.find_each { |e| e.enrollment_state.ensure_current_state }

counts = {
  accounts: Account.count,
  users: User.count,
  courses: Course.count,
  course_sections: CourseSection.count,
  enrollments: Enrollment.count,
  group_categories: GroupCategory.count,
  groups: Group.count,
  group_memberships: GroupMembership.count
}
puts counts.inspect
puts EnrollmentState.group(:state).count.inspect
