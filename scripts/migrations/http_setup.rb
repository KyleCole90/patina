# Seed data for Gate 1 HTTP parity (migrations route group).
# Run via: bin/rails runner rust/scripts/migrations/http_setup.rb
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

now = Time.now.utc.change(usec: 0)
begin
  root = Account.default
  root.settings ||= {}
  root.settings[:enable_offline_web_export] = false
  root.save!
  root.enable_feature!(:epub_export)

  site_admin_acct = Account.site_admin

  # Users + tokens
  def make_user(name, root)
    u = User.create!(name: name, workflow_state: "registered")
    u.pseudonyms.create!(unique_id: "#{name.downcase.gsub(/\W+/, '_')}_#{u.id}@example.com", account: root, workflow_state: "active")
    u.reload
    UserAccountAssociation.find_or_create_by!(user: u, account: root, depth: 0)
    tok = u.access_tokens.create!(purpose: "http_diff")
    [u, tok.full_token]
  end

  teacher, teacher_tok = make_user("Mig Teacher", root)
  student, student_tok = make_user("Mig Student", root)
  admin, admin_tok = make_user("Mig Admin", root)
  site_admin, site_admin_tok = make_user("Mig SiteAdmin", root)
  root.account_users.create!(user: admin)
  site_admin_acct.account_users.create!(user: site_admin)

  # Primary course + source course + public course
  course = root.courses.create!(name: "Migrations Main Course", course_code: "MIG101", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")

  src_course = root.courses.create!(name: "Migrations Source Course", course_code: "SRC101", workflow_state: "available")
  src_course.enroll_teacher(teacher, enrollment_state: "active")

  pub_course = root.courses.create!(name: "Public Export Course", course_code: "PUB101", workflow_state: "available", is_public: true)
  pub_course.enroll_teacher(teacher, enrollment_state: "active")

  epub_course2 = root.courses.create!(name: "Epub Create Course", course_code: "EPUB2", workflow_state: "available")
  epub_course2.enroll_student(student, enrollment_state: "active")

  # Group + User context
  group = course.groups.create!(name: "Mig Group", account: root)
  group.add_user(teacher, "accepted", false)
  group.leader = teacher
  group.save!

  # Content inside course & src_course for selective content_list
  ag = course.assignment_groups.create!(name: "Assignments")
  asgn = course.assignments.create!(title: "HW 1", assignment_group: ag, points_possible: 10, workflow_state: "published")
  page = course.wiki_pages.create!(title: "Welcome Page", body: "<p>Hello</p>", workflow_state: "active")
  topic = course.discussion_topics.create!(title: "Intro Discussion", message: "Say hi", workflow_state: "active")
  ann = course.announcements.create!(title: "Course Notice", message: "Heads up", workflow_state: "active")
  mod = course.context_modules.create!(name: "Module 1", workflow_state: "active")
  root_folder = Folder.root_folders(course).first
  att = course.attachments.create!(
    filename: "syllabus.txt",
    display_name: "syllabus.txt",
    content_type: "text/plain",
    folder: root_folder,
    uploaded_data: StringIO.new("hello world"),
  )

  src_ag = src_course.assignment_groups.create!(name: "Source Group")
  src_asgn = src_course.assignments.create!(title: "Source HW", assignment_group: src_ag, points_possible: 20, workflow_state: "published")
  src_page = src_course.wiki_pages.create!(title: "Source Page", body: "<p>Src</p>", workflow_state: "active")

  # ContentMigration rows
  cm_done = course.content_migrations.create!(
    user: teacher,
    migration_type: "course_copy_importer",
    source_course: src_course,
    workflow_state: "imported",
    started_at: now - 300,
    finished_at: now - 60,
    migration_settings: {
      source_course_id: src_course.id,
      copy_options: { everything: true },
    },
  )
  cm_done_prog = Progress.create!(context: cm_done, tag: "content_migration", workflow_state: "completed", completion: 100)
  cm_done.update!(progress: 100)

  cm_select = course.content_migrations.create!(
    user: teacher,
    migration_type: "course_copy_importer",
    source_course: src_course,
    workflow_state: "waiting_for_select",
    migration_settings: {
      source_course_id: src_course.id,
      selective_import: true,
    },
  )
  Progress.create!(context: cm_select, tag: "content_migration", workflow_state: "running", completion: 50)

  # Migration issues
  issue_warn = cm_done.migration_issues.create!(
    issue_type: "warning",
    description: "Missing external link",
    workflow_state: "active",
  )
  issue_err = cm_done.migration_issues.create!(
    issue_type: "error",
    description: "Broken question",
    error_message: "RuntimeError: boom",
    workflow_state: "resolved",
  )

  # ContentExport rows
  ce_att = course.attachments.create!(
    filename: "export.imscc",
    display_name: "export.imscc",
    content_type: "application/zip",
    folder: root_folder,
    uploaded_data: StringIO.new("PK\x03\x04"),
  )
  ce_done = course.content_exports.create!(
    user: teacher,
    export_type: "common_cartridge",
    workflow_state: "exported",
    attachment: ce_att,
  )
  Progress.create!(context: ce_done, tag: "content_export", workflow_state: "completed", completion: 100)

  ce_waiting = course.content_exports.create!(
    user: teacher,
    export_type: "qti",
    workflow_state: "created",
  )
  Progress.create!(context: ce_waiting, tag: "content_export", workflow_state: "queued", completion: 0)

  ce_pub = pub_course.content_exports.create!(
    user: nil,
    export_type: "zip",
    workflow_state: "exported",
  )

  # Blueprint (MasterCourses)
  bp_course = root.courses.create!(name: "Blueprint Master", course_code: "BP100", workflow_state: "available", sis_source_id: "BP-SIS-1")
  bp_course.enroll_teacher(teacher, enrollment_state: "active")
  bp_template = MasterCourses::MasterTemplate.set_as_master_course(bp_course)
  bp_template.default_restrictions = { content: true, points: false, due_dates: true, availability_dates: false }
  bp_template.save!

  bp_ag = bp_course.assignment_groups.create!(name: "BP Assignments")
  bp_asgn = bp_course.assignments.create!(title: "BP Exam", assignment_group: bp_ag, points_possible: 100, workflow_state: "published")
  bp_page = bp_course.wiki_pages.create!(title: "BP Syllabus Page", body: "<p>BP</p>", workflow_state: "active")
  bp_tag = bp_template.create_content_tag_for!(bp_asgn)
  bp_tag.restrictions = { content: true, points: true }
  bp_tag.save!

  child_course = root.courses.create!(name: "Blueprint Child 1", course_code: "CH101", workflow_state: "available", sis_source_id: "CH-SIS-1")
  child_course.enroll_teacher(teacher, enrollment_state: "active")
  child_course2 = root.courses.create!(name: "Blueprint Child 2", course_code: "CH102", workflow_state: "available")
  child_course2.enroll_teacher(teacher, enrollment_state: "active")

  sub = bp_template.add_child_course!(child_course)
  mm = bp_template.master_migrations.create!(
    user: teacher,
    workflow_state: "completed",
    comment: "Initial sync",
    exports_started_at: now - 600,
    imports_queued_at: now - 500,
    imports_completed_at: now - 400,
    migration_settings: { send_notification: false, copy_settings: true },
    export_results: {
      selective: {
        subscriptions: [sub.id],
        created: { "assignments" => [bp_tag.migration_id] },
        updated: {},
        deleted: {},
      },
    },
  )
  child_asgn = child_course.assignments.create!(title: "BP Exam", points_possible: 100, workflow_state: "published")
  MasterCourses::ChildContentTag.create!(
    child_subscription: sub,
    content: child_asgn,
    migration_id: bp_tag.migration_id,
    root_account: root,
  )
  child_cm = child_course.content_migrations.create!(
    user: teacher,
    migration_type: "master_course_import",
    workflow_state: "imported",
    child_subscription_id: sub.id,
    started_at: now - 480,
    finished_at: now - 410,
    migration_settings: { master_migration_id: mm.id },
  )
  MasterCourses::MigrationResult.create!(
    master_migration: mm,
    child_subscription: sub,
    content_migration: child_cm,
    import_type: "selective",
    state: "completed",
    results: {
      bp_tag.migration_id => {
        imported: true,
        locked: true,
        exceptions: [],
      },
    },
  )

  # EpubExport
  epub_att = course.attachments.create!(
    filename: "course.epub",
    display_name: "course.epub",
    content_type: "application/epub+zip",
    folder: root_folder,
    uploaded_data: StringIO.new("EPUBDATA"),
  )
  epub = EpubExport.create!(
    course: course,
    user: student,
    workflow_state: "exported",
    epub_attachment: epub_att,
  )
  Progress.create!(context: epub, tag: "epub_export", workflow_state: "completed", completion: 100)

  # Clear any delayed jobs created as side-effects of seeding
  Delayed::Job.delete_all

  puts({
    now: now.iso8601,
    root_account_id: root.id,
    teacher_id: teacher.id,
    teacher_tok: teacher_tok,
    student_id: student.id,
    student_tok: student_tok,
    admin_id: admin.id,
    admin_tok: admin_tok,
    site_admin_id: site_admin.id,
    site_admin_tok: site_admin_tok,
    course_id: course.id,
    src_course_id: src_course.id,
    pub_course_id: pub_course.id,
    epub_course2_id: epub_course2.id,
    group_id: group.id,
    asgn_id: asgn.id,
    page_id: page.id,
    cm_done_id: cm_done.id,
    cm_select_id: cm_select.id,
    issue_warn_id: issue_warn.id,
    issue_err_id: issue_err.id,
    ce_done_id: ce_done.id,
    ce_waiting_id: ce_waiting.id,
    ce_pub_id: ce_pub.id,
    bp_course_id: bp_course.id,
    bp_template_id: bp_template.id,
    bp_asgn_id: bp_asgn.id,
    bp_page_id: bp_page.id,
    child_course_id: child_course.id,
    child_course2_id: child_course2.id,
    sub_id: sub.id,
    mm_id: mm.id,
    child_cm_id: child_cm.id,
    epub_id: epub.id,
  }.to_json)
end
