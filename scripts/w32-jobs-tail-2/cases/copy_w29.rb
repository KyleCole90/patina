require "/gate/case_helper"
# w29's seven course-copy / content-migration cases (scripts/w29 gate1_parity.py
# seed), compared table by table instead of through a Ruby summary:
# full copy, outcomes only, settings only, all but settings, all but
# assignments, a date-shifted copy, and a selective CC module import.
gate_case do
  Account.default.reload
  PluginSetting.where(name: "qti_converter").delete_all
  PluginSetting.create!(name: "qti_converter", settings: { "enabled" => "true" })
  root = Account.default
  term = root.default_enrollment_term
  teacher = User.create!(name: "Copy Teacher")
  teacher.pseudonyms.create!(unique_id: "copy_teacher@example.com", account: root, workflow_state: "active")

  src = root.courses.create!(
    name: "Source Course",
    course_code: "SRC-101",
    enrollment_term: term,
    workflow_state: "available",
    default_view: "modules",
    syllabus_body: "<p>Source syllabus</p>",
    start_at: Time.utc(2016, 5, 1, 10, 5, 0),
    tab_configuration: [
      { "id" => 0 }, { "id" => 14 }, { "id" => 8 }, { "id" => 5 },
      { "id" => 6 }, { "id" => 2 }, { "id" => 3, "hidden" => true }
    ]
  )
  src.lock_all_announcements = true
  src.save!
  src.enroll_teacher(teacher, enrollment_state: "active")

  ag = src.assignment_groups.create!(name: "Group 1")
  src.assignments.create!(title: "Assignment 1", points_possible: 10, assignment_group: ag, workflow_state: "published")
  # w29 also made a quiz; Rails here has no vendor/QTIMigrationTool (the
  # python QTI converter), so it drops quizzes that Rust converts
  src.discussion_topics.create!(title: "Topic 1", message: "<p>watup?</p>", allow_rating: true)
  src.announcements.create!(title: "Migration Ann", message: "<p>Locked ann</p>")
  src.wiki_pages.create!(title: "Some Page", body: "<p>hi</p>")
  Attachment.create!(
    filename: "wut.txt", display_name: "huh?",
    uploaded_data: StringIO.new("uh huh."),
    folder: Folder.unfiled_folder(src), context: src
  )
  src.calendar_events.create!(title: "Monday Event", start_at: "2016-05-09")
  src.context_modules.create!(name: "A Module")
  lo = src.created_learning_outcomes.create!(short_description: "Outcome 1", context: src)
  src.root_outcome_group.add_outcome(lo)

  # LTI 1.3 registration + deployment + ContextControl
  reg = Lti::Registration.create!(
    account: root,
    name: "Test LTI Reg",
    vendor: "Test",
    workflow_state: "on",
    created_by: teacher,
    updated_by: teacher,
    admin_nickname: "Test LTI Reg"
  )
  dk = DeveloperKey.create!(
    account: root,
    name: "Test LTI DK",
    workflow_state: "active",
    is_lti_key: true,
    public_jwk_url: "http://127.0.0.1/jwks",
    lti_registration: reg
  )
  tc = Lti::ToolConfiguration.new(
    developer_key: dk,
    unified_tool_id: "test-unified-id",
    lti_registration: reg
  )
  tc.save!(validate: false)
  tool = src.context_external_tools.create!(
    name: "Test LTI Tool",
    domain: "127.0.0.1",
    consumer_key: "key",
    shared_secret: "secret",
    developer_key: dk,
    lti_registration: reg,
    lti_version: "1.3",
    workflow_state: "anonymous"
  )
  ctrl = Lti::ContextControl.create!(
    course: src,
    deployment: tool,
    registration: reg,
    available: true,
    workflow_state: "active",
    created_by: teacher,
    updated_by: teacher
  )

  def make_dest(root, term, teacher, name)
    c = root.courses.create!(name: name, course_code: name.upcase.tr(" ", "-"), enrollment_term: term, workflow_state: "available")
    c.enroll_teacher(teacher, enrollment_state: "active")
    c
  end

  # Case 1: full course copy
  d1 = make_dest(root, term, teacher, "Dest Full")
  cm1 = ContentMigration.create!(context: d1, user: teacher, source_course: src, copy_options: { everything: true }, migration_type: "course_copy_importer")
  cm1.queue_migration

  # Case 2: only outcomes
  d2 = make_dest(root, term, teacher, "Dest Only Outcomes")
  cm2 = ContentMigration.create!(context: d2, user: teacher, source_course: src, copy_options: { everything: false, all_learning_outcomes: true }, migration_type: "course_copy_importer")
  cm2.queue_migration

  # Case 3: only course_settings
  d3 = make_dest(root, term, teacher, "Dest Only Settings")
  cm3 = ContentMigration.create!(context: d3, user: teacher, source_course: src, copy_options: { everything: false, all_course_settings: true }, migration_type: "course_copy_importer")
  cm3.queue_migration

  # Case 4: except course_settings
  d4 = make_dest(root, term, teacher, "Dest Except Settings")
  except_opts = {
    everything: false, all_assignment_groups: true, all_assignments: true, all_context_modules: true,
    all_learning_outcomes: true, all_quizzes: true, all_assessment_question_banks: true,
    all_folders: true, all_attachments: true, all_wiki_pages: true, all_discussion_topics: true,
    all_calendar_events: true, all_context_external_tools: true, all_learning_outcome_groups: true,
    all_rubrics: true, all_course_settings: false
  }
  cm4 = ContentMigration.create!(context: d4, user: teacher, source_course: src, copy_options: except_opts, migration_type: "course_copy_importer")
  cm4.queue_migration

  # Case 5: except assignments
  d5 = make_dest(root, term, teacher, "Dest Except Assignments")
  cm5 = ContentMigration.create!(context: d5, user: teacher, source_course: src, copy_options: except_opts.merge(all_assignments: false, all_course_settings: true), migration_type: "course_copy_importer")
  cm5.queue_migration

  # Case 6: date shift (all_day_date shifted +7 days)
  d6 = make_dest(root, term, teacher, "Dest Date Shift")
  cm6 = ContentMigration.create!(
    context: d6, user: teacher, source_course: src,
    copy_options: { everything: true },
    migration_type: "course_copy_importer"
  )
  cm6.set_date_shift_options({ shift_dates: "1", old_start_date: "2016-05-01", new_start_date: "2016-05-08", old_end_date: "", new_end_date: "" }.with_indifferent_access)
  cm6.save!
  cm6.queue_migration

  # Case 7: selective CC submodule import (cc_full_test.zip -> Study Guide I_00002)
  d7 = make_dest(root, term, teacher, "Dest CC Submodule")
  cm7 = ContentMigration.create!(context: d7, user: teacher, migration_type: "common_cartridge_importer")
  att7 = Attachment.new(context: cm7, filename: "file.zip")
  att7.uploaded_data = File.open("spec/fixtures/migration/cc_full_test.zip", "rb")
  att7.save!
  cm7.attachment = att7
  cm7.migration_settings[:import_immediately] = true
  cm7.migration_settings[:migration_ids_to_import] = { copy: { context_modules: { "I_00002" => "1" } } }
  cm7.save!
  cm7.queue_migration

  # keep only the seven migration jobs
  Delayed::Job.where.not(id: Delayed::Job.where("tag LIKE '%Worker#perform'").select(:id)).delete_all
end
