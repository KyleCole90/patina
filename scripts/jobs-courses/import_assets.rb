# Mount the output of cartridge.rb at /tmp/cartridge.log. Feed Rails its
# converted JSON and Rust the original cartridge from the same migration.
raise unless Rails.env.test?
filename = nil
source = nil
data = nil
File.foreach("/tmp/cartridge.log") do |line|
  filename = JSON.parse(line.delete_prefix("FILE "))["filename"] if line.start_with?("FILE ")
  next unless line.start_with?("BYTES ")
  if filename.end_with?(".imscc")
    source = line.delete_prefix("BYTES ").strip
  elsif filename.start_with?("exported_data_cm_")
    Zip::File.open_buffer(StringIO.new(Base64.strict_decode64(line.delete_prefix("BYTES ").strip))) do |zip|
      data = JSON.parse(zip.read("course_export.json")).with_indifferent_access
    end
    break
  end
end
raise unless source && data
puts "SOURCE #{source}"
account = Account.default
course = Course.create!(account:, name: "Asset target", workflow_state: "available")
user = User.create!(name: "Importer")
course.enroll_teacher(user, enrollment_state: "active")
wiki = course.wiki
migration = course.content_migrations.create!(user:, migration_type: "common_cartridge_importer",
  migration_settings: {migration_ids_to_import: {copy: {everything: true}}})
puts "TARGET #{[course.id, account.id, wiki.id].to_json}"
puts "DATA #{data.to_json}"
Timecop.freeze(Time.now.utc.change(usec: 0)) do
  puts "NOW #{Time.now.utc.strftime("%FT%T")}"
  Course.transaction do
    Delayed::Job.transaction do
      course.full_migration_hash = data
      course.assignment_group_no_drop_assignments = {}
      ActiveRecord::Base.skip_touch_context do
        Importers::AssignmentGroupImporter.process_migration(data, migration)
        Importers::WikiPageImporter.process_migration(data, migration)
        Assignment.suspend_due_date_caching { Importers::AssignmentImporter.process_migration(data, migration) }
      end
      raise migration.migration_issues.map(&:description).inspect unless migration.migration_issues.empty?
      ids = { "Assignment" => course.assignments.active.sole.id, "WikiPage" => course.wiki_pages.active.sole.id }
      %w[assignment_groups wiki_pages wiki_page_lookups assignments post_policies].each do |table|
        filter = table == "post_policies" ? "course_id=#{course.id} AND assignment_id IS NOT NULL" : "context_type='Course' AND context_id=#{course.id}"
        puts "ROW #{table} #{Course.connection.select_value("SELECT to_jsonb(t)::text FROM public.#{table} t WHERE #{filter}")}"
      end
      ids.each do |type, id|
        version = Version.find_by!(versionable_type: type, versionable_id: id)
        puts "VERSION #{type} #{version.yaml.to_json}"
      end
      raise ActiveRecord::Rollback
    end
    raise ActiveRecord::Rollback
  end
end
