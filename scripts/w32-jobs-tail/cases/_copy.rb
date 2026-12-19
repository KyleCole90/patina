require "/gate/case_helper"
# CourseCopyWorker. COPY_MODE:
#   template         - Course#copy_from_course_template (initiated_source: :course_template)
#   template_invalid - the same, from a cached export, with invalid date shift options: every cm.save
#                      fails, cm.save! raises RecordInvalid -> RetriableError
#   missing_source   - a course copy whose source course does not exist
#   plain            - an ordinary course copy of the same source (control)
gate_case do
  account = Account.default; teacher = User.find(W[:teacher])
  mode = ENV.fetch("COPY_MODE")
  if mode == "missing_source"
    dest = Course.create!(account:, name: "Copy target")
    cm = dest.content_migrations.create!(user: teacher, migration_type: "course_copy_importer", workflow_state: "created",
                                         migration_settings: { source_course_id: 999_999, import_immediately: true })
    cm.queue_migration
  elsif mode == "plain"
    source = Course.create!(account:, name: "Source")
    source.wiki_pages.create!(title: "Welcome", body: "<p>hello</p>")
    source.assignments.create!(title: "Source Assignment", points_possible: 10, workflow_state: "published")
    dest = Course.create!(account:, name: "Copy target")
    cm = dest.content_migrations.create!(user: teacher, migration_type: "course_copy_importer", workflow_state: "created",
                                         source_course: source,
                                         migration_settings: { source_course_id: source.id, import_immediately: true })
    cm.copy_options = { everything: true }
    cm.save!
    Delayed::Job.delete_all
    cm.queue_migration
  else
    template = Course.create!(account:, name: "Template", template: true)
    template.wiki_pages.create!(title: "Welcome", body: "<p>hello</p>")
    template.assignments.create!(title: "Template Assignment", points_possible: 10, workflow_state: "published")
    account.update!(course_template: template)
    Delayed::Job.delete_all
    dest = Course.create!(account:, name: "From template")
    if mode == "template_invalid"
      # a cached template export (find_suitable_content_export), so the job
      # goes straight to cm.save!
      ContentExport.create!(context: template, export_type: ContentExport::COURSE_TEMPLATE_COPY,
                            workflow_state: "exported_for_course_copy",
                            settings: { selected_content: { everything: true, attachments: {} } }.with_indifferent_access)
      cm = dest.content_migrations.last
      cm.migration_settings[:date_shift_options] = { shift_dates: true, remove_dates: true }
      cm.save(validate: false)
    end
  end
end
