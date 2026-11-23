# Runs under `rails runner` against canvas_policy_coursework (see world_coursework.sh).
# Builds a seeded permission world exercising Assignment, Submission, DiscussionTopic,
# and DiscussionEntry policies: unpublished/locked assignments, differentiated
# assignments (overrides), group assignments, graded/ungraded discussions, discussion
# sections, anonymous grading, moderated grading, peer reviews, grading periods,
# post policies, limited student access, and plagiarism reports.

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

  sub1 = Account.create!(name: "Sub 1", parent_account: default)
  sub2 = Account.create!(name: "Sub 2", parent_account: sub1)
  sub3 = Account.create!(name: "Sub 3", parent_account: other)
  [Account.find_by(id: 0), *roots].compact.each(&:manually_created_courses_account)
  accounts = [default, other, sub1, sub2, sub3]

  # Account settings & feature flags read by coursework rules
  default.settings[:enable_limited_access_for_students] = true
  other.settings[:lock_all_announcements] = { value: true, locked: false }
  sub1.settings[:allow_assign_to_differentiation_tags] = { value: true, locked: false }
  sub3.settings[:allow_assign_to_differentiation_tags] = { value: false, locked: true }
  accounts.each(&:save!)

  %i[allow_limited_access_for_students peer_review_allocation_and_grading].each do |flag|
    default.enable_feature!(flag)
  rescue => e
    warn "could not enable #{flag}: #{e.message}"
  end

  # Custom roles
  custom_roles = [
    default.roles.create!(name: "Custom Teacher", base_role_type: "TeacherEnrollment"),
    default.roles.create!(name: "Custom TA", base_role_type: "TaEnrollment"),
    default.roles.create!(name: "Custom Student", base_role_type: "StudentEnrollment"),
    default.roles.create!(name: "Custom Admin", base_role_type: "AccountMembership"),
    other.roles.create!(name: "Other Teacher", base_role_type: "TeacherEnrollment"),
    other.roles.create!(name: "Other Admin", base_role_type: "AccountMembership")
  ]
  roles = Role.where(workflow_state: %w[built_in active]).order(:id).to_a

  # Role overrides biased toward coursework permissions
  hot = %w[
    manage_grades view_all_grades manage_assignments_add manage_assignments_edit
    manage_assignments_delete select_final_grade read_forum post_to_forum create_forum
    moderate_forum read_announcements view_group_pages manage_groups_add
    manage_groups_manage manage_groups_delete read_roster read_course_content
    manage_course_content_add manage_course_content_edit manage_course_content_delete
    manage_courses_admin
  ]
  120.times do
    acct = pick([site_admin] + accounts)
    root_id = acct.root_account.id
    candidates = roles.select { |r| r.root_account_id == root_id }
    next if candidates.empty?

    role = pick(candidates)
    perm = pick(hot)
    ro = RoleOverride.find_or_initialize_by(context: acct, role:, permission: perm)
    ro.assign_attributes(
      enabled: chance(0.6),
      locked: chance(0.2),
      applies_to_self: true,
      applies_to_descendants: true
    )
    ro.save!
  end

  # Users (34 users + nil = 35 user contexts)
  users = 34.times.map { |i| User.create!(name: "User #{i}", workflow_state: "registered") }
  users.each_with_index do |u, i|
    root = i.even? ? default : other
    u.pseudonyms.create!(
      unique_id: "u#{i}@#{root.id}.example",
      account: root,
      password: "asdfasdf1",
      password_confirmation: "asdfasdf1"
    )
  end

  # Account admins
  site_admin.account_users.find_or_create_by!(
    user: users[0],
    role: Role.get_built_in_role("AccountAdmin", root_account_id: site_admin.id)
  )
  default.account_users.create!(
    user: users[1],
    role: Role.get_built_in_role("AccountAdmin", root_account_id: default.id)
  )
  sub1.account_users.create!(user: users[2], role: custom_roles[3])
  other.account_users.create!(user: users[3], role: custom_roles[5])

  # Courses with diverse settings and multiple sections
  courses = 8.times.map do |i|
    acct = accounts[i % accounts.size]
    c = acct.courses.create!(name: "Course #{i}")
    c.allow_student_discussion_topics = false if i % 3 == 1
    c.allow_student_discussion_editing = false if i % 3 == 2
    c.allow_student_forum_attachments = false if i % 4 == 1
    c.allow_student_discussion_reporting = false if i % 4 == 2
    c.lock_all_announcements = true if i % 4 == 3
    c.enable_course_paces = true if i == 6
    c.save!
    c
  end

  # Post policies on some courses
  PostPolicy.find_or_initialize_by(course: courses[0], assignment_id: nil).update!(post_manually: true)
  PostPolicy.find_or_initialize_by(course: courses[1], assignment_id: nil).update!(post_manually: false)

  # Grading periods on courses[0] and courses[2]
  closed_gps = {}
  open_gps = {}
  [courses[0], courses[2]].each do |c|
    gpg = c.grading_period_groups.create!(title: "GPG #{c.id}")
    closed_gps[c.id] = gpg.grading_periods.create!(
      title: "Closed GP",
      start_date: days(-90),
      end_date: days(-10),
      close_date: days(-5)
    )
    open_gps[c.id] = gpg.grading_periods.create!(
      title: "Open GP",
      start_date: days(-10),
      end_date: days(30),
      close_date: days(40)
    )
  end

  # Multiple sections per course
  sections_by_course = {}
  courses.each do |c|
    s1 = c.default_section
    s2 = c.course_sections.create!(name: "Section B")
    s3 = c.course_sections.create!(name: "Section C")
    sections_by_course[c.id] = [s1, s2, s3]
  end

  # Enrollments: students, teachers, TAs, designers, observers, section-limited, states
  students_by_course = Hash.new { |h, k| h[k] = [] }
  teachers_by_course = Hash.new { |h, k| h[k] = [] }
  courses.each_with_index do |c, ci|
    secs = sections_by_course[c.id]
    # Teachers / TAs / Designers
    teacher_u = users[4 + (ci % 4)]
    ta_u = users[8 + (ci % 4)]
    designer_u = users[12 + (ci % 3)]
    c.enroll_user(teacher_u, "TeacherEnrollment", enrollment_state: "active", course_section: secs[0])
    e_ta = c.enroll_user(ta_u, "TaEnrollment", enrollment_state: "active", course_section: secs[1])
    e_ta.update!(limit_privileges_to_course_section: true) if ci.even?
    c.enroll_user(designer_u, "DesignerEnrollment", enrollment_state: "active", course_section: secs[0])
    teachers_by_course[c.id] += [teacher_u, ta_u]

    # Students spread across sections
    student_pool = users[15..27]
    student_pool.each_with_index do |su, si|
      sec = secs[si % secs.size]
      e = c.enroll_user(su, "StudentEnrollment", enrollment_state: "active", course_section: sec, allow_multiple_enrollments: true)
      if si == 10
        e.update_column(:workflow_state, "completed")
      elsif si == 11
        e.update_column(:workflow_state, "inactive")
      elsif si == 12
        e.update_column(:workflow_state, "invited")
      end
      students_by_course[c.id] << su
    end

    # Observers: one linked to a student, one unlinked
    obs1 = users[28 + (ci % 3)]
    obs2 = users[31 + (ci % 3)]
    c.enroll_user(obs1, "ObserverEnrollment", enrollment_state: "active", course_section: secs[0], associated_user_id: student_pool[0].id)
    c.enroll_user(obs2, "ObserverEnrollment", enrollment_state: "active", course_section: secs[1])
  end
  courses[0].student_view_student
  courses[1].student_view_student

  # Groups (collaborative & non-collaborative differentiation tags)
  groups_by_course = {}
  group_cats_by_course = {}
  diff_groups_by_course = {}
  courses.first(4).each_with_index do |c, ci|
    gc = c.group_categories.create!(name: "Project Groups #{ci}")
    group_cats_by_course[c.id] = gc
    g1 = gc.groups.create!(name: "Group 1", context: c)
    g2 = gc.groups.create!(name: "Group 2", context: c)
    studs = students_by_course[c.id]
    g1.add_user(studs[0])
    g1.add_user(studs[1])
    g1.update!(leader: studs[0])
    gm_mod = g1.group_memberships.find_by(user_id: studs[1].id)
    gm_mod&.update!(moderator: true)
    g2.add_user(studs[2])
    g2.add_user(studs[3])
    groups_by_course[c.id] = [g1, g2]

    # Non-collaborative differentiation tag group
    dgc = c.group_categories.create!(name: "Diff Tags #{ci}", non_collaborative: true)
    dg = dgc.groups.create!(name: "Tag A", context: c, non_collaborative: true)
    dg.add_user(studs[4])
    dg.add_user(studs[5])
    diff_groups_by_course[c.id] = dg
  end

  # Assignments covering every policy branch
  assignments = []
  courses.each_with_index do |c, ci|
    secs = sections_by_course[c.id]
    studs = students_by_course[c.id]
    teach = teachers_by_course[c.id].first

    # 1. Standard published online_text_entry assignment
    a1 = c.assignments.create!(
      title: "Standard #{ci}",
      submission_types: "online_text_entry",
      workflow_state: "published",
      points_possible: 10,
      due_at: days(5)
    )
    assignments << a1

    # 2. Unpublished assignment
    a2 = c.assignments.create!(
      title: "Unpublished #{ci}",
      submission_types: "online_upload",
      workflow_state: "unpublished",
      points_possible: 10
    )
    assignments << a2

    # 3. Locked assignment (future unlock_at or past lock_at)
    a3 = c.assignments.create!(
      title: "Locked #{ci}",
      submission_types: "online_text_entry",
      workflow_state: "published",
      unlock_at: ci.even? ? days(10) : days(-20),
      lock_at: ci.even? ? nil : days(-2),
      points_possible: 10
    )
    assignments << a3

    # 4. Differentiated assignment with ADHOC + CourseSection overrides (only_visible_to_overrides)
    a4 = c.assignments.create!(
      title: "Differentiated #{ci}",
      submission_types: "online_text_entry",
      workflow_state: "published",
      only_visible_to_overrides: true,
      points_possible: 20
    )
    ov_sec = a4.assignment_overrides.create!(
      set_type: "CourseSection",
      set_id: secs[0].id,
      title: "Sec 0",
      due_at_overridden: true,
      due_at: days(7),
      unlock_at_overridden: true,
      unlock_at: days(-5)
    )
    ov_adhoc = a4.assignment_overrides.create!(
      set_type: "ADHOC",
      title: "Adhoc",
      lock_at_overridden: true,
      lock_at: ci.even? ? days(10) : days(-1)
    )
    ov_adhoc.assignment_override_students.create!(user: studs[2])
    ov_adhoc.assignment_override_students.create!(user: studs[3])
    if ci < 4 && groups_by_course[c.id]
      a4.update!(group_category: group_cats_by_course[c.id])
      a4.assignment_overrides.create!(
        set_type: "Group",
        set_id: groups_by_course[c.id][0].id,
        title: "Group 1 Ov",
        due_at_overridden: true,
        due_at: days(8)
      )
    end
    assignments << a4

    # 5. Moderated / Anonymous grading OR Peer reviews + Turnitin/VeriCite
    is_moderated = ci < 4
    a5 = c.assignments.create!(
      title: "Moderated Peer #{ci}",
      submission_types: ci.even? ? "online_upload" : "on_paper",
      workflow_state: "published",
      points_possible: 25,
      moderated_grading: is_moderated,
      grader_count: is_moderated ? 2 : nil,
      final_grader_id: (ci == 0 || ci == 1) ? teach.id : nil,
      grades_published_at: (ci == 1 || ci == 3) ? days(-1) : nil,
      anonymous_grading: ci.even?,
      peer_reviews: !is_moderated,
      peer_review_submission_required: !is_moderated && ci.even?,
      due_at: ci.even? ? days(-2) : days(5),
      turnitin_settings: { originality_report_visibility: %w[immediate after_grading after_due_date never][ci % 4] }
    )
    PostPolicy.find_or_initialize_by(course: c, assignment: a5).update!(post_manually: ci.odd?)
    assignments << a5
  end

  # Submissions across assignments
  submissions = []
  assignments.each_with_index do |a, ai|
    c = a.context
    studs = students_by_course[c.id]
    teach = teachers_by_course[c.id].first
    next if a.workflow_state == "deleted"

    # Create 2 submissions per assignment with varied states
    studs.first(2).each_with_index do |su, si|
      sub = a.submissions.find_or_initialize_by(user: su)
      sub.course = c
      if si == 0
        sub.submission_type = "online_text_entry"
        sub.body = "Answer #{ai}"
        sub.submitted_at = days(-3)
        sub.workflow_state = %w[submitted graded pending_review][ai % 3]
        if sub.workflow_state == "graded"
          sub.score = 8.5
          sub.grade = "8.5"
          sub.graded_at = days(-2)
          sub.grader = teach
          sub.grade_matches_current_submission = (ai % 2 == 0)
        end
        sub.posted_at = days(-1) if ai % 2 == 0
        sub.excused = true if ai % 5 == 0
        if closed_gps[c.id] && ai % 3 == 0
          sub.grading_period = closed_gps[c.id]
        elsif open_gps[c.id]
          sub.grading_period = open_gps[c.id]
        end
        if ai % 4 == 1
          sub.turnitin_data = { provider: "vericite", similarity_score: 12 }
        elsif ai % 4 == 2
          sub.turnitin_data = { similarity_score: 5 }
        end
      else
        sub.workflow_state = ai % 4 == 3 ? "deleted" : "unsubmitted"
        sub.posted_at = days(-1) if ai % 3 == 1
        sub.excused = true if ai % 6 == 0
      end
      sub.save!(validate: false)
      submissions << sub
    end

    # Peer review AssessmentRequest on peer_reviews assignments
    if a.peer_reviews && submissions.last(2).first
      target_sub = a.submissions.find_by(user_id: studs[0].id)
      if target_sub
        AssessmentRequest.create!(
          asset: target_sub,
          user: studs[0],
          assessor: studs[1],
          assessor_asset: target_sub,
          workflow_state: "assigned"
        )
      end
    end
  end

  # DiscussionTopics: regular, graded, announcement, locked, unpublished, section-specific,
  # differentiated ungraded, group root + child topics
  topics = []
  courses.first(6).each_with_index do |c, ci|
    secs = sections_by_course[c.id]
    studs = students_by_course[c.id]
    teach = teachers_by_course[c.id].first

    # 1. Ungraded active discussion authored by student, allow_rating
    t1 = c.discussion_topics.create!(
      title: "Student Topic #{ci}",
      message: "Hello",
      user: studs[0],
      workflow_state: "active",
      allow_rating: true,
      only_graders_can_rate: ci.odd?
    )
    topics << t1

    # 2. Graded discussion (linked to an Assignment)
    a_disc = c.assignments.create!(
      title: "Graded Disc Assign #{ci}",
      submission_types: "discussion_topic",
      workflow_state: ci.even? ? "published" : "unpublished",
      points_possible: 15,
      only_visible_to_overrides: ci == 2
    )
    if ci == 2
      a_disc.assignment_overrides.create!(
        set_type: "CourseSection",
        set_id: secs[0].id,
        title: "Disc Sec 0"
      )
    end
    t2 = c.discussion_topics.create!(
      title: "Graded Topic #{ci}",
      message: "Discuss",
      user: teach,
      assignment: a_disc,
      workflow_state: ci.even? ? "active" : "unpublished",
      locked: ci == 3
    )
    assignments << a_disc
    topics << t2

    # 3. Announcement (active, delayed, or locked)
    t3 = c.announcements.create!(
      title: "Announcement #{ci}",
      message: "Notice",
      user: teach,
      workflow_state: ci == 1 ? "post_delayed" : "active",
      delayed_post_at: ci == 1 ? days(5) : nil,
      lock_at: ci == 2 ? days(-1) : nil,
      unlock_at: ci == 3 ? days(3) : nil,
      locked: ci == 4
    )
    topics << t3

    # 4. Section-specific discussion topic
    t4 = c.discussion_topics.create!(
      title: "Section Topic #{ci}",
      message: "Sec only",
      user: teach,
      workflow_state: "active"
    )
    t4.update_column(:is_section_specific, true)
    t4.reload
    t4.discussion_topic_section_visibilities.create!(course_section: secs[0], workflow_state: "active")
    topics << t4

    # 5. Differentiated ungraded discussion (with section + diff tag overrides)
    if ci < 4
      t5 = c.discussion_topics.create!(
        title: "Diff Ungraded #{ci}",
        message: "Diff",
        user: teach,
        workflow_state: "active",
        only_visible_to_overrides: true
      )
      t5.assignment_overrides.create!(
        set_type: "CourseSection",
        set_id: secs[1].id,
        title: "Sec 1"
      )
      if diff_groups_by_course[c.id]
        t5.assignment_overrides.create!(
          set_type: "Group",
          set_id: diff_groups_by_course[c.id].id,
          title: "Diff Tag"
        )
      end
      topics << t5
    end

    # 6. Group discussion: root_topic on Course (auto-creates child_topics on Groups) + standalone Group topic
    if ci < 3 && groups_by_course[c.id]
      root_t = c.discussion_topics.create!(
        title: "Group Root #{ci}",
        message: "Group disc",
        user: teach,
        workflow_state: "active",
        group_category: group_cats_by_course[c.id]
      )
      child_g = groups_by_course[c.id][0]
      child_t = root_t.child_topics.first || child_g.discussion_topics.create!(
        title: "Group Child #{ci}",
        message: "Child",
        user: studs[0],
        workflow_state: "active",
        root_topic: root_t
      )
      standalone_g = child_g.discussion_topics.create!(
        title: "Standalone Group Topic #{ci}",
        message: "Group only",
        user: studs[0],
        workflow_state: "active"
      )
      topics << root_t
      topics << child_t
      topics << standalone_g
    end
  end

  # DiscussionEntries across topics
  entries = []
  topics.each_with_index do |t, ti|
    c = t.context.is_a?(Course) ? t.context : t.context.context
    next unless c.is_a?(Course)

    studs = students_by_course[c.id]
    teach = teachers_by_course[c.id].first
    # Leave some topics without active entries so DiscussionTopic#delete rule sees both empty and non-empty
    next if ti % 5 == 0

    e1 = t.discussion_entries.create!(message: "Entry 1 on #{ti}", user: studs[0])
    entries << e1
    if ti.even?
      e2 = t.discussion_entries.create!(message: "Reply on #{ti}", user: teach, parent_id: e1.id)
      entries << e2
    end
  end

  # Set final course workflow states (available, completed, created, claimed)
  courses.each_with_index do |c, i|
    ws = %w[available available available available available completed created claimed][i % 8]
    c.update_column(:workflow_state, ws)
  end

  User.update_account_associations(User.pluck(:id))
end

EnrollmentState.force_recalculation(Enrollment.pluck(:id))
Enrollment.find_each { |e| e.enrollment_state.ensure_current_state }

counts = {
  accounts: Account.count,
  users: User.count,
  courses: Course.count,
  enrollments: Enrollment.count,
  assignments: Assignment.count,
  submissions: Submission.count,
  discussion_topics: DiscussionTopic.count,
  discussion_entries: DiscussionEntry.count,
  overrides: AssignmentOverride.count,
  groups: Group.count
}
puts counts.inspect
