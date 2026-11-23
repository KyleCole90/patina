# Seeds slot DB (default 12) for the assignment/submission/group/locked_for/avatar
# serializer differential and HTTP parity gates.
require "json"
require Rails.root.join("spec/support/test_database_utils").to_s

conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map do |t|
  "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})"
end
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction do
  conn.execute("SET LOCAL session_replication_role = replica")
  dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") }
end
Account.ensure_dummy_root_account
Rails.cache.clear
LocalCache.reset
MultiCache.reset
Setting.reset_cache!
Account.clear_special_account_cache!(force: true)

ENV["POLICY_SEED"] ||= ENV.fetch("SERIALIZER_SEED", "4242")
load Rails.root.join("rust/scripts/policy/world.rb").to_s

S = Random.new(Integer(ENV["POLICY_SEED"]) + 19)
def spick(list) = list[S.rand(list.size)]
def schance(p) = S.rand < p

default = Account.default
default.allowed_services = "+avatars"
default.settings[:enable_profiles] = true
default.settings[:can_add_pronouns] = true
default.save!

users = User.order(:id).to_a
users.each_with_index do |u, i|
  next if u.deleted?

  if schance(0.75)
    cc = u.communication_channels.create!(path: "asg_u#{i}@mail.example", path_type: "email")
    cc.confirm!
  end
end

courses = Course.where(workflow_state: "available").order(:id).limit(4).to_a
now = Time.zone.now.change(usec: 0)

created_groups = []
created_assignments = []
created_submissions = []

courses.each_with_index do |c, ci|
  # Ensure course has 2+ sections
  sec_a = c.default_section
  sec_b = c.course_sections.create!(name: "Section B #{ci}")
  sec_c = c.course_sections.create!(name: "Section C #{ci}")

  students = c.enrollments.where(type: "StudentEnrollment", workflow_state: "active").map(&:user).uniq
  if students.size < 4
    users.reject(&:deleted?).first(6).each_with_index do |u, idx|
      next if c.enrollments.where(user_id: u.id).exists?

      sec = idx.even? ? sec_a : sec_b
      e = c.enroll_user(u, "StudentEnrollment", enrollment_state: "active", section: sec)
      students << e.user
    end
  end
  teachers = c.enrollments.where(type: "TeacherEnrollment", workflow_state: "active").map(&:user).uniq
  if teachers.empty?
    t_user = users.reject { |u| u.deleted? || students.include?(u) }.first
    if t_user
      c.enroll_user(t_user, "TeacherEnrollment", enrollment_state: "active", section: sec_a)
      teachers << t_user
    end
  end

  # Ensure an observer watching first student
  obs_user = users.reject { |u| u.deleted? || students.include?(u) || teachers.include?(u) }.first
  if obs_user && students.first && !c.enrollments.where(user_id: obs_user.id).exists?
    c.enroll_user(obs_user, "ObserverEnrollment", enrollment_state: "active", section: sec_a, associated_user_id: students.first.id)
  end

  # Enable manual post policy on odd courses
  if ci.odd?
    PostPolicy.create!(course: c, post_manually: true)
  end

  # Group category + groups for group assignments
  gc = c.group_categories.create!(name: "Project Groups #{ci}")
  grp1 = gc.groups.create!(name: "Alpha #{ci}", context: c)
  grp2 = gc.groups.create!(name: "Beta #{ci}", context: c)
  students[0..1].each { |st| grp1.add_user(st, "accepted") }
  students[2..3].to_a.each { |st| grp2.add_user(st, "accepted") }

  # Assignment groups with weights, rules, SIS, integration_data
  ag1 = c.assignment_groups.create!(
    name: "Homework #{ci}",
    position: 1,
    group_weight: 40.0,
    sis_source_id: "ag-sis-#{ci}-1",
    integration_data: { "vendor" => "acme", "code" => ci + 1 }
  )
  ag2 = c.assignment_groups.create!(
    name: "Exams & Quizzes #{ci}",
    position: 2,
    group_weight: 60.0,
    rules: "drop_lowest:1\ndrop_highest:0\n"
  )
  created_groups.concat([ag1.id, ag2.id])

  # 1. Published basic assignment with description, due date, open window, upload extensions, SIS, rubric
  a_basic = c.assignments.create!(
    title: "Essay #{ci}",
    description: "<p>Write a short essay</p>",
    assignment_group: ag1,
    points_possible: 100.0,
    grading_type: "points",
    submission_types: "online_text_entry,online_upload",
    allowed_extensions: %w[pdf docx],
    due_at: now + 3.days,
    unlock_at: now - 2.days,
    lock_at: now + 7.days,
    allowed_attempts: 3,
    post_to_sis: true,
    sis_source_id: "asg-sis-#{ci}",
    integration_id: "asg-int-#{ci}",
    integration_data: { "ext" => "val#{ci}" },
    important_dates: true,
    workflow_state: "published"
  )
  # Add never_drop rule on ag1 pointing to a_basic
  ag1.update!(rules: "drop_lowest:1\nnever_drop:#{a_basic.id}\n")

  # Rubric + LearningOutcome attached to a_basic
  lo = LearningOutcome.create!(context: c, title: "Outcome #{ci}", short_description: "LO #{ci}", vendor_guid: "guid-#{ci}")
  rubric = c.rubrics.create!(
    title: "Essay Rubric #{ci}",
    points_possible: 100.0,
    free_form_criterion_comments: ci.even?,
    data: [
      {
        id: "crit_1",
        points: 60.0,
        description: "Content",
        long_description: "Depth of analysis",
        criterion_use_range: false,
        learning_outcome_id: lo.id,
        ratings: [
          { id: "rat_1", points: 60.0, description: "Full Marks", long_description: "Great work" },
          { id: "rat_2", points: 0.0, description: "No Marks", long_description: nil }
        ]
      },
      {
        id: "crit_2",
        points: 40.0,
        description: "Style",
        long_description: "",
        ignore_for_scoring: false,
        ratings: [
          { id: "rat_3", points: 40.0, description: "Clear" },
          { id: "rat_4", points: 0.0, description: "Unclear" }
        ]
      }
    ]
  )
  rubric.associate_with(a_basic, c, purpose: "grading", use_for_grading: true, hide_score_total: ci.odd?, hide_points: false)

  # Score statistic on a_basic
  ScoreStatistic.create!(
    assignment: a_basic,
    minimum: 62.5,
    maximum: 98.0,
    mean: 83.44,
    count: 6,
    lower_q: 75.0,
    median: 85.0,
    upper_q: 92.5
  )

  # 2. Unpublished assignment
  a_unpub = c.assignments.create!(
    title: "Draft Lab #{ci}",
    description: "Draft instructions",
    assignment_group: ag1,
    points_possible: 25.0,
    grading_type: "percent",
    submission_types: "online_url",
    omit_from_final_grade: true,
    workflow_state: "unpublished"
  )
  a_unpub.update_column(:hide_in_gradebook, true)

  # 3. Future unlock_at (locked for students) + duplicate_of a_basic
  a_locked_future = c.assignments.create!(
    title: "Future Locked #{ci}",
    description: "<p>Secret prompt</p>",
    assignment_group: ag1,
    points_possible: 50.0,
    grading_type: "points",
    submission_types: "online_text_entry",
    unlock_at: now + 5.days,
    due_at: now + 10.days,
    duplicate_of_id: a_basic.id,
    workflow_state: "published"
  )

  # 4. Past lock_at (locked with can_view: true)
  a_locked_past = c.assignments.create!(
    title: "Past Closed #{ci}",
    description: "Closed prompt",
    assignment_group: ag1,
    points_possible: 10.0,
    grading_type: "pass_fail",
    submission_types: "on_paper",
    due_at: now - 5.days,
    lock_at: now - 2.days,
    workflow_state: "published"
  )

  # 5. Overrides assignment (section + adhoc + only_visible_to_overrides)
  a_ov = c.assignments.create!(
    title: "Differentiated #{ci}",
    description: "",
    assignment_group: ag1,
    points_possible: 30.0,
    grading_type: "points",
    submission_types: "online_text_entry",
    due_at: now + 4.days,
    only_visible_to_overrides: ci.even?,
    workflow_state: "published"
  )
  a_ov.assignment_overrides.create!(
    set: sec_a,
    title: sec_a.name,
    due_at: now + 6.days,
    due_at_overridden: true,
    unlock_at: now - 1.day,
    unlock_at_overridden: true
  )
  if students.first
    ov_adhoc = a_ov.assignment_overrides.create!(
      set_type: "ADHOC",
      title: "1 student",
      due_at: now + 9.days,
      due_at_overridden: true,
      lock_at: now + 12.days,
      lock_at_overridden: true
    )
    ov_adhoc.assignment_override_students.build(user: students.first, assignment: a_ov).save!(validate: false)
  end

  # 6. Group assignment with group override
  a_group = c.assignments.create!(
    title: "Group Project #{ci}",
    assignment_group: ag1,
    points_possible: 50.0,
    grading_type: "points",
    submission_types: "online_upload",
    group_category: gc,
    grade_group_students_individually: ci.odd?,
    due_at: now + 8.days,
    workflow_state: "published"
  )
  a_group.assignment_overrides.create!(
    set: grp1,
    title: grp1.name,
    due_at: now + 11.days,
    due_at_overridden: true
  )

  # 7. Peer reviews (manual & automatic)
  a_peer = c.assignments.create!(
    title: "Peer Review #{ci}",
    assignment_group: ag2,
    points_possible: 20.0,
    grading_type: "points",
    submission_types: "online_text_entry",
    peer_reviews: true,
    automatic_peer_reviews: ci.even?,
    anonymous_peer_reviews: ci.odd?,
    intra_group_peer_reviews: false,
    peer_review_count: 2,
    peer_reviews_assign_at: now + 5.days,
    due_at: now + 4.days,
    workflow_state: "published"
  )

  # 8. Anonymous & moderated grading
  a_mod = c.assignments.create!(
    title: "Moderated Exam #{ci}",
    assignment_group: ag2,
    points_possible: 100.0,
    grading_type: "points",
    submission_types: "online_text_entry",
    anonymous_grading: true,
    anonymous_instructor_annotations: true,
    moderated_grading: true,
    grader_count: 2,
    final_grader_id: teachers.first&.id,
    graders_anonymous_to_graders: true,
    grader_comments_visible_to_graders: false,
    grader_names_visible_to_final_grader: true,
    grades_published_at: ci.odd? ? now - 1.hour : nil,
    workflow_state: "published"
  )

  # 9. External tool assignment
  tool = c.context_external_tools.create!(
    name: "Ext Tool #{ci}",
    domain: "tool.example.org",
    url: "https://tool.example.org/launch",
    consumer_key: "key",
    shared_secret: "secret"
  )
  a_ext = c.assignments.create!(
    title: "External Tool #{ci}",
    assignment_group: ag2,
    points_possible: 15.0,
    grading_type: "points",
    submission_types: "external_tool",
    external_tool_tag_attributes: {
      url: "https://tool.example.org/launch?x=1",
      new_tab: true,
      content: tool
    },
    workflow_state: "published"
  )
  Lti::ResourceLink.create!(
    context: a_ext,
    context_external_tool: tool,
    resource_link_uuid: a_ext.lti_context_id,
    title: "Tool Link #{ci}",
    custom: { "foo" => "bar" },
    workflow_state: "active"
  )

  # 10. Classic Quiz as assignment
  quiz = c.quizzes.create!(
    title: "Quiz #{ci}",
    quiz_type: "assignment",
    points_possible: 20.0,
    assignment_group: ag2,
    anonymous_submissions: ci.odd?,
    workflow_state: "published"
  )
  a_quiz = quiz.assignment

  # 11. Discussion topic as assignment
  dt = c.discussion_topics.create!(
    title: "Graded Discussion #{ci}",
    message: "Discuss here",
    workflow_state: "active",
    locked: ci.odd?,
    assignment: Assignment.new(
      context: c,
      title: "Graded Discussion #{ci}",
      assignment_group: ag2,
      points_possible: 10.0,
      grading_type: "points",
      submission_types: "discussion_topic",
      workflow_state: "published"
    )
  )
  a_disc = dt.assignment

  # 12. Module-locked assignments (unpublished module + time-locked module)
  a_mod_unpub = c.assignments.create!(
    title: "In Unpub Module #{ci}",
    description: "Hidden by unpub module",
    assignment_group: ag2,
    points_possible: 10.0,
    grading_type: "points",
    submission_types: "none",
    could_be_locked: true,
    workflow_state: "published"
  )
  cm_unpub = c.context_modules.create!(name: "Draft Module #{ci}", workflow_state: "unpublished")
  cm_unpub.add_item(type: "assignment", id: a_mod_unpub.id)

  a_mod_time = c.assignments.create!(
    title: "In Timed Module #{ci}",
    description: "Hidden by timed module",
    assignment_group: ag2,
    points_possible: 10.0,
    grading_type: "not_graded",
    submission_types: "not_graded",
    could_be_locked: true,
    workflow_state: "published"
  )
  cm_time = c.context_modules.create!(name: "Week 2 #{ci}", workflow_state: "active", unlock_at: now + 3.days)
  cm_time.add_item(type: "assignment", id: a_mod_time.id)

  asg_list = [a_basic, a_unpub, a_locked_future, a_locked_past, a_ov, a_group, a_peer, a_mod, a_ext, a_quiz, a_disc, a_mod_unpub, a_mod_time].compact
  created_assignments.concat(asg_list.map(&:id))

  # Create rich submissions variety
  if students.any?
    s0 = students[0]
    s1 = students[1] || s0
    s2 = students[2] || s0
    s3 = students[3] || s0

    # Graded & posted late submission with points_deducted
    sub1 = a_basic.submissions.where(user: s0).first_or_initialize
    sub1.assign_attributes(
      submission_type: "online_text_entry",
      body: "<p>My essay answer</p>",
      submitted_at: now - 1.hour,
      cached_due_date: now - 3.hours,
      score: 87.5,
      grade: "87.5",
      points_deducted: 2.5,
      late_policy_status: "late",
      seconds_late_override: 7200,
      graded_at: now - 30.minutes,
      grader_id: teachers.first&.id,
      posted_at: now - 10.minutes,
      attempt: 1,
      extra_attempts: 1,
      grade_matches_current_submission: true,
      workflow_state: "graded",
      sticker: "star"
    )
    sub1.save!(validate: false)
    created_submissions << sub1.id

    # Submitted ungraded & unposted, late by due date
    sub2 = a_basic.submissions.where(user: s1).first_or_initialize
    sub2.assign_attributes(
      submission_type: "online_url",
      url: "https://example.org/work",
      submitted_at: now - 10.minutes,
      cached_due_date: now - 2.days,
      attempt: 1,
      workflow_state: "submitted",
      redo_request: true,
      student_entered_score: 95.0
    )
    sub2.save!(validate: false)
    created_submissions << sub2.id

    # Missing submission (past due, unsubmitted)
    sub3 = a_basic.submissions.where(user: s2).first_or_initialize
    sub3.assign_attributes(
      cached_due_date: now - 2.days,
      late_policy_status: "missing",
      workflow_state: "unsubmitted"
    )
    sub3.save!(validate: false)
    created_submissions << sub3.id

    # Excused submission
    sub4 = a_basic.submissions.where(user: s3).first_or_initialize
    sub4.assign_attributes(
      excused: true,
      grade: "EX",
      grader_id: teachers.first&.id,
      graded_at: now - 5.minutes,
      posted_at: now - 5.minutes,
      workflow_state: "graded"
    )
    sub4.save!(validate: false)
    created_submissions << sub4.id

    # Group submission + proxy submitter
    sub_g = a_group.submissions.where(user: s0).first_or_initialize
    sub_g.assign_attributes(
      submission_type: "online_text_entry",
      body: "Group work",
      group_id: grp1.id,
      proxy_submitter_id: teachers.first&.id,
      submitted_at: now - 1.hour,
      attempt: 1,
      workflow_state: "submitted"
    )
    sub_g.save!(validate: false)
    created_submissions << sub_g.id

    # Unposted graded submission on moderated/anonymous assignment
    sub_m = a_mod.submissions.where(user: s0).first_or_initialize
    sub_m.assign_attributes(
      submission_type: "online_text_entry",
      body: "Exam response",
      submitted_at: now - 2.hours,
      score: 90.0,
      grade: "90",
      graded_at: now - 1.hour,
      grader_id: teachers.first&.id,
      posted_at: ci.odd? ? now - 30.minutes : nil,
      attempt: 1,
      workflow_state: "graded"
    )
    sub_m.save!(validate: false)
    created_submissions << sub_m.id

    # External tool basic_lti_launch submission
    sub_e = a_ext.submissions.where(user: s0).first_or_initialize
    sub_e.assign_attributes(
      submission_type: "basic_lti_launch",
      url: "https://tool.example.org/sub/1",
      submitted_at: now - 1.hour,
      attempt: 1,
      workflow_state: "submitted"
    )
    sub_e.save!(validate: false)
    created_submissions << sub_e.id

    # Resubmitted submission (grade_matches_current_submission: false)
    sub_r = a_peer.submissions.where(user: s0).first_or_initialize
    sub_r.assign_attributes(
      submission_type: "online_text_entry",
      body: "Second draft",
      submitted_at: now - 5.minutes,
      score: 15.0,
      grade: "15",
      graded_at: now - 1.hour,
      grader_id: teachers.first&.id,
      posted_at: now - 1.hour,
      attempt: 2,
      grade_matches_current_submission: false,
      workflow_state: "submitted"
    )
    sub_r.save!(validate: false)
    created_submissions << sub_r.id
  end
end

EnrollmentState.force_recalculation(Enrollment.pluck(:id))
Enrollment.find_each { |e| e.enrollment_state.ensure_current_state }

tokens = {}
User.order(:id).limit(48).each do |u|
  next if u.deleted? || u.pseudonyms.active.none?

  tokens[u.id] = u.access_tokens.create!(purpose: "serializers_assignments").full_token
end

puts({
  users: User.order(:id).pluck(:id),
  courses: courses.map(&:id),
  assignment_groups: created_groups.uniq,
  assignments: created_assignments.uniq,
  submissions: created_submissions.uniq,
  tokens:
}.to_json)
