require "/gate/case_helper"
# CourseCopyWorker. COPY_MODE:
#   template         - Course#copy_from_course_template (initiated_source: :course_template)
#   template_invalid - the same, from a cached export, with invalid date shift options: every cm.save
#                      fails, cm.save! raises RecordInvalid -> RetriableError
#   missing_source   - a course copy whose source course does not exist
#   plain            - an ordinary course copy of the same source (control)
#   plain_invalid    - the plain copy with invalid date shift options: every cm.save fails
#   instfs           - the plain copy with InstFS on (the loopback fake) and a course file in it
#   instfs_folder    - the same file in a hidden folder, linked from a page
#   instfs_fail      - the same, while the fake answers 503 to every upload
gate_case do
  account = Account.default; teacher = User.find(W[:teacher])
  mode = ENV.fetch("COPY_MODE")
  if mode == "missing_source"
    dest = Course.create!(account:, name: "Copy target")
    cm = dest.content_migrations.create!(user: teacher, migration_type: "course_copy_importer", workflow_state: "created",
                                         migration_settings: { source_course_id: 999_999, import_immediately: true })
    cm.queue_migration
  elsif mode.start_with?("plain", "instfs")
    source = Course.create!(account:, name: "Source")
    source.wiki_pages.create!(title: "Welcome", body: "<p>hello</p>")
    source.assignments.create!(title: "Source Assignment", points_possible: 10, workflow_state: "published")
    if mode.start_with?("instfs")
      PluginSetting.where(name: "inst_fs").delete_all
      PluginSetting.create!(name: "inst_fs", settings: {}, disabled: false)
      # bytes live in the fake (FAKE_SEEDS), so the case setup uploads nothing
      att = Attachment.new(context: source, folder: Folder.root_folders(source).first, filename: "notes.txt",
                           display_name: "notes.txt", content_type: "text/plain", size: 4,
                           md5: Digest::MD5.hexdigest("data"), workflow_state: "processed", file_state: "available")
      att.instfs_uuid = "cccccccc-0000-4000-8000-000000000001"
      att.save!(validate: false)
      if mode == "instfs_folder"
        folder = Folder.assert_path("course files/Readings", source)
        folder.update!(workflow_state: "hidden")
        att.update!(folder:)
        page = source.wiki_pages.first
        page.updating_user = teacher
        page.update!(body: %(<a href="/courses/#{source.id}/files/#{att.id}/download">Notes</a>))
      end
    end
    dest = Course.create!(account:, name: "Copy target")
    cm = dest.content_migrations.create!(user: teacher, migration_type: "course_copy_importer", workflow_state: "created",
                                         source_course: source,
                                         migration_settings: { source_course_id: source.id, import_immediately: true })
    cm.copy_options = { everything: true }
    cm.save!
    if mode == "plain_invalid"
      cm.migration_settings[:date_shift_options] = { shift_dates: true, remove_dates: true }
      cm.save(validate: false)
    end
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
