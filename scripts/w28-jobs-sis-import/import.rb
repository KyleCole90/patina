# Run on a private slot, save the seeded database, then replay the listed
# account jobs with the Rust worker against the same attachments.
raise unless Rails.env.test? && ENV.fetch("CANVAS_DATABASE_TEST").match?(/\Acanvas_test_\d+\z/)
require "timecop"
require "base64"
require "tmpdir"

files = {
  accounts: "account_id,parent_account_id,name,status\nA,,Youth,active",
  terms: "term_id,name,status\nT,\"Winter, 2026\",active",
  courses: "course_id,short_name,long_name,account_id,term_id,status\nC,CS,Computing,A,T,active\nD,DS,Data,A,T,active",
  sections: "section_id,course_id,name,status\nS,C,Class,active",
  xlists: "xlist_course_id,section_id,status\nD,S,active",
  users: "user_id,login_id,first_name,last_name,status\nU,sis-student,Ali,Last,active\nV,sis-observer,Lee,Smith,active",
  logins: "user_id,login_id,existing_user_id\nW,sis-alt,U",
  enrollments: "course_id,user_id,role,section_id,status\nD,U,student,S,active",
  admins: "account_id,user_id,role,status\nA,V,AccountAdmin,active",
  group_categories: "group_category_id,account_id,category_name,status\nGC,A,Teams,active",
  groups: "group_id,group_category_id,account_id,name,status\nG,GC,A,Study,available",
  group_memberships: "group_id,user_id,status\nG,U,accepted",
  user_observers: "observer_id,student_id,status\nV,U,active",
  change_sis_id: "old_id,new_id,type\nT,T2,term",
  remaster: "term_id,name,status\nX,Summer,active\nY,Fall,active",
  diff: "term_id,name,status\nX,Summer 2,active\nZ,Spring,active",
  invalid: "term_id,name,status\n,Missing,active\nT3,Improper,bad"
}
if ENV["SIS_FILES"]
  files = files.slice(*ENV.fetch("SIS_FILES").split(",").map(&:to_sym))
end
Timecop.freeze(Time.utc(2026, 12, 1)) do
  account = Account.create!(name: "SIS imports")
  if files.key?(:group_memberships) && !files.key?(:users)
    user = User.create!(name: "Existing student", workflow_state: "registered")
    user.pseudonyms.create!(account:, unique_id: "existing-sis", sis_user_id: "U")
  end
  if ENV["SIS_FILES"]&.split(",")&.include?("grades")
    course = Course.create!(account:, name: "Grades", workflow_state: "available")
    student = User.create!(name: "Grade student", workflow_state: "registered")
    enrollment = course.enroll_user(student, "StudentEnrollment", enrollment_state: "active")
    files[:grades] = "enrollment_id,grade_publishing_status,message\n#{enrollment.id},published,OK"
  end
  Dir.mktmpdir do |dir|
    files.each_with_index do |(name, contents), index|
      path = File.join(dir, "#{name}.csv")
      File.write(path, "#{contents}\n")
      file = Canvas::UploadedFile.new(path, "text/csv")
      batch = SisBatch.create_with_attachment(account, "instructure_csv", file) do |b|
        b.created_at = Time.now.utc - (files.length - index).seconds
        b.enable_diffing("terms-test", name == :remaster) if %i[remaster diff].include?(name)
      end
      puts "INPUT=#{[name, batch.id, batch.attachment.id, batch.attachment.full_filename].to_json}"
    end
  end
  SisBatch.queue_job_for_account(account)
  job = Delayed::Job.where(tag: "SisBatch.process_all_for_account").order(:id).last
  puts "JOBS=#{[[job.id, job.tag]].to_json}"
  sequences = ApplicationRecord.connection.select_rows("SELECT sequencename,last_value FROM pg_sequences WHERE schemaname='public' AND last_value IS NOT NULL")
  puts "SEQUENCES=#{sequences.to_json}"
  Delayed::Job.transaction do
    ApplicationRecord.transaction do
      Delayed::Worker.define_singleton_method(:current_job) { job }
      job.invoke_job
      job.destroy!
      account.sis_batches.order(:id).each do |b|
        puts "BATCH=#{[b.id, b.workflow_state, b.data[:error_message], b.processing_warnings, b.processing_errors, b.data[:counts]&.reject { |_, n| n.zero? }].to_json}"
      end
      Attachment.where(context_type: "SisBatch", context_id: account.sis_batches.select(:id)).each do |att|
        puts "FILE=#{[att.id, att.filename, Base64.strict_encode64(File.binread(att.full_filename))].to_json}"
      end
      tables = %w[accounts account_users users pseudonyms communication_channels courses course_sections enrollment_terms
                  enrollments enrollment_states scores groups group_categories group_memberships user_observers
                  user_account_associations course_account_associations attachments sis_batches parallel_importers
                  sis_batch_roll_back_data sis_batch_errors progresses delayed_jobs failed_jobs messages]
      result = tables.to_h do |table|
        conn = %w[delayed_jobs failed_jobs].include?(table) ? Delayed::Job.connection : ApplicationRecord.connection
        [table, conn.select_value("SELECT COALESCE(jsonb_agg(t ORDER BY to_jsonb(t)),'[]') FROM public.#{table} t")]
      end
      puts "RESULT=#{result.to_json}"
      raise ActiveRecord::Rollback
    end
    raise ActiveRecord::Rollback
  end
end
