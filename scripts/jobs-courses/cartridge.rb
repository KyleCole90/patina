# Rails reference for the export, conversion, import and course copy boundaries.
raise unless Rails.env.test?
account = Account.default
user = User.create!(name: "Cartridge teacher")
make_course = lambda do |name|
  Course.create!(account:, name:, workflow_state: "available").tap do |course|
    course.enroll_teacher(user, enrollment_state: "active")
  end
end
source = make_course.call("Cartridge source")
source.wiki_pages.create!(title: "Reading", body: "<p>Required reading</p>", workflow_state: "active")
source.assignments.create!(title: "Essay", points_possible: 10, submission_types: "online_text_entry", workflow_state: "published")
# Only run the job created in this fixture, even on a reused slot.
def perform(job, record)
  raise unless job.handler.include?(" #{record.id}\n")
  puts "INPUT #{[job.id, job.tag, job.handler].to_json}"
  prev = Delayed::Job.maximum(:id)
  Delayed::Worker.running_job(job) { job.invoke_job }
  puts "RESULT #{record.reload.attributes.to_json}"
  puts "PROGRESS #{record.job_progress&.reload&.attributes.to_json}"
  puts "CHILDREN #{Delayed::Job.where("id > ?", prev).order(:id).pluck(:tag, :handler).to_json}"
  if record.is_a?(ContentMigration)
    puts "ISSUES #{record.migration_issues.map(&:attributes).to_json}"
    puts "IMPORTED #{[record.context.wiki_pages.active.pluck(:title), record.context.assignments.active.pluck(:title)].to_json}"
  end
  raise record.workflow_state if record.workflow_state == "failed"
  if record.is_a?(ContentMigration) && record.workflow_state == "imported"
    raise unless record.context.wiki_pages.active.pluck(:title) == ["Reading"]
    raise unless record.context.assignments.active.pluck(:title) == ["Essay"]
    raise unless record.migration_issues.empty?
    assets = {
      "AssignmentGroup" => record.context.assignment_groups.active.pluck(:migration_id, :id),
      "WikiPage" => record.context.wiki_pages.active.pluck(:migration_id, :id),
      "Assignment" => record.context.assignments.active.pluck(:migration_id, :id, :assignment_group_id)
    }
    puts "ASSETS #{assets.to_json}"
  end
  files = [record.attachment]
  files.push(record.exported_attachment, record.overview_attachment) if record.is_a?(ContentMigration)
  files.compact.uniq.each do |att|
    puts "FILE #{att.attributes.to_json}"
    puts "BYTES #{Base64.strict_encode64(att.open.read)}"
  end
  job.destroy
end
# Stay in a provisioned partition for versions and audit records.
Timecop.freeze(Time.now.utc.change(usec: 0)) do
  export = source.content_exports.create!(user:, export_type: "common_cartridge")
  export.initialize_job_progress
  export.export(ENV["CC_VERSION"] ? {version: ENV["CC_VERSION"]} : {})
  perform(Delayed::Job.where(tag: "ContentExport#export").order(:id).last, export)
  target = make_course.call("Cartridge destination")
  migration = target.content_migrations.create!(user:, migration_type: "common_cartridge_importer", attachment: export.attachment, migration_settings: {import_immediately: false})
  migration.queue_migration
  perform(Delayed::Job.where(tag: "CC::Importer::CCWorker#perform").order(:id).last, migration)
  raise unless migration.workflow_state == "exported"
  migration.queue_migration
  perform(Delayed::Job.where(tag: "ContentMigration#import_content").order(:id).last, migration)
  raise unless migration.workflow_state == "imported"
  copy = make_course.call("Direct copy")
  migration = copy.content_migrations.create!(user:, migration_type: "course_copy_importer", source_course: source, migration_settings: {copy_options: {everything: true}})
  migration.queue_migration
  perform(Delayed::Job.where(tag: "Canvas::Migration::Worker::CourseCopyWorker#perform").order(:id).last, migration)
  raise unless migration.workflow_state == "imported"
end
