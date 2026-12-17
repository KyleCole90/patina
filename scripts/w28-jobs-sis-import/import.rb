# Run on a private slot, save the seeded database, then replay the listed
# account jobs with the Rust worker against the same attachments.
raise unless Rails.env.test? && ENV.fetch("CANVAS_DATABASE_TEST").match?(/\Acanvas_test_\d+\z/)
require "timecop"
require "base64"
require "tmpdir"
require "zip"

if ENV.fetch("SIS_FILES", "").split(",").include?("crossroot_mapped")
  resolver = proc do |raw, *_args|
    map = JSON.parse(Setting.get("sis_cross_root_accounts", "{}"))
    aid = map[raw.to_s]
    aid ? Account.find_by(id: aid) : nil
  end
  SIS::UserImporter::Work.define_method(:root_account_from_id, &resolver)
  SIS::EnrollmentImporter::Work.define_method(:root_account_from_id, &resolver)
  SIS::AdminImporter::Work.define_method(:root_account_from_id, &resolver)
end

files = {
  accounts: "account_id,parent_account_id,name,status\nA,,Youth,active",
  terms: "term_id,name,status\nT,\"Winter, 2026\",active",
  abstract_courses: "abstract_course_id,short_name,long_name,account_id,term_id,status\nAC,Base,Base course,A,T,active",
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
  modes = ENV.fetch("SIS_FILES", "").split(",")
  if modes.include?("resume")
    job = Delayed::Job.where(tag: "SisBatch.process_all_for_account").order(:id).last
    account = job.payload_object.args.first
  else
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
    if modes.include?("tags")
      account.enable_feature!(:institutional_tags)
      account.settings[:allow_assign_to_differentiation_tags] = { value: true }
      account.save!
      files[:tag_sets] = "tag_set_id,course_id,set_name,status\nTS,D,Small teams,active"
      files[:tags] = "tag_id,tag_set_id,course_id,name,status\nDT,TS,D,Blue,available"
      files[:members] = "tag_id,user_id,status\nDT,U,accepted"
      files[:categories] = "category_id,name,description,status\nIC,Programs,Program names,active"
      files[:institutional] = "institutional_tag_id,category_id,name,description,status\nIT,IC,Computing,CS students,active"
      files[:associations] = "institutional_tag_id,user_id,status\nIT,U,active"
    end
    if modes.include?("parallel")
      files[:parallel] = "term_id,name,status\n" + (1..(modes.include?("split") ? 105 : 55)).map { |i| "P#{i},Parallel #{i},active" }.join("\n")
    end
    if modes.include?("cleanup")
      prior = account.sis_batches.create!(workflow_state: "imported", data: { import_type: "instructure_csv" })
      term = account.default_enrollment_term
      old = Course.create!(account:, name: "Old", course_code: "O", workflow_state: "claimed", sis_source_id: "old", sis_batch_id: prior.id)
      replacement = Course.create!(account:, name: "Replacement", course_code: "N", workflow_state: "claimed", sis_source_id: "new")
      replacement.default_section.update!(sis_source_id: "new-section")
      section = old.default_section
      section.update!(sis_source_id: "old-section", sis_batch_id: prior.id)
      student = User.create!(name: "SIS cleanup", workflow_state: "registered")
      student.pseudonyms.create!(account:, unique_id: "cleanup-student", sis_user_id: "K")
      old.enroll_user(student, "StudentEnrollment", enrollment_state: "active").update!(sis_batch_id: prior.id)
      files[:cleanup_enrollments] = "course_id,user_id,role,section_id,status\nnew,K,student,new-section,active"
      files[:cleanup_sections] = "section_id,course_id,name,status\nnew-section,new,Replacement,active"
      files[:cleanup_courses] = "course_id,short_name,long_name,status\nnew,N,Replacement,active"
    end
    batch_user = nil
    zips = {}
    if modes.include?("temp")
      if modes.include?("temp_disabled")
        account.disable_feature!(:temporary_enrollments)
      else
        account.enable_feature!(:temporary_enrollments)
      end
      batch_user = User.create!(name: "Batch Admin", workflow_state: "registered")
      tc1 = Course.create!(account:, name: "Temp Course 1", course_code: "TC1", workflow_state: "available", sis_source_id: "TC1")
      Course.create!(account:, name: "Temp Course 2", course_code: "TC2", workflow_state: "available", sis_source_id: "TC2")
      prov = User.create!(name: "Provider", workflow_state: "registered")
      prov.pseudonyms.create!(account:, unique_id: "prov-login", sis_user_id: "PROV")
      recip = User.create!(name: "Recipient", workflow_state: "registered")
      recip.pseudonyms.create!(account:, unique_id: "recip-login", sis_user_id: "RECIP")
      recip2 = User.create!(name: "Recipient Deleted", workflow_state: "registered")
      recip2.pseudonyms.create!(account:, unique_id: "recip2-login", sis_user_id: "RECIP2")
      recip3 = User.create!(name: "Recipient Concluded", workflow_state: "registered")
      recip3.pseudonyms.create!(account:, unique_id: "recip3-login", sis_user_id: "RECIP3")
      tc1.enroll_user(prov, "TeacherEnrollment", enrollment_state: "active")
      if account.feature_enabled?(:temporary_enrollments)
        p2 = account.temporary_enrollment_pairings.create!(created_by: batch_user, ending_enrollment_state: "deleted")
        e2 = tc1.enroll_user(recip2, "StudentEnrollment", enrollment_state: "active",
                             temporary_enrollment_source_user_id: prov.id, temporary_enrollment_pairing_id: p2.id)
        e2.destroy!
        p3 = account.temporary_enrollment_pairings.create!(created_by: batch_user, ending_enrollment_state: "completed")
        e3 = tc1.enroll_user(recip3, "StudentEnrollment", enrollment_state: "active",
                             temporary_enrollment_source_user_id: prov.id, temporary_enrollment_pairing_id: p3.id)
        e3.conclude
      end
      files[:temp_enrollments] = [
        "course_id,user_id,role,status,start_date,end_date,temporary_enrollment_source_user_id",
        "TC1,RECIP,teacher,active,2026-11-01T00:00:00Z,2043-09-30T23:08:51Z,PROV",
        "TC1,RECIP,student,active,,,PROV",
        "TC1,RECIP,student,active,2026-12-10T00:00:00Z,2026-12-01T00:00:00Z,PROV",
        "TC1,PROV,teacher,active,2026-11-01T00:00:00Z,2043-09-30T23:08:51Z,PROV",
        "TC1,RECIP,student,active,2026-11-01T00:00:00Z,2043-09-30T23:08:51Z,NOPE",
        "TC2,PROV,student,active,2026-11-01T00:00:00Z,2043-09-30T23:08:51Z,RECIP",
        "TC1,RECIP2,student,active,,,",
        "TC1,RECIP3,student,active,,,"
      ].join("\n")
    end
    if modes.include?("multiterm")
      prior = account.sis_batches.create!(workflow_state: "imported", data: { import_type: "instructure_csv" })
      t1 = account.enrollment_terms.create!(name: "Term 1", sis_source_id: "MT1", workflow_state: "active")
      t2 = account.enrollment_terms.create!(name: "Term 2", sis_source_id: "MT2", workflow_state: "active")
      c1 = Course.create!(account:, enrollment_term: t1, name: "MT Course 1", course_code: "MTC1", workflow_state: "claimed", sis_source_id: "MTC1", sis_batch_id: prior.id)
      c2 = Course.create!(account:, enrollment_term: t2, name: "MT Course 2", course_code: "MTC2", workflow_state: "claimed", sis_source_id: "MTC2", sis_batch_id: prior.id)
      c1.default_section.update!(sis_source_id: "MTS1", sis_batch_id: prior.id)
      c2.default_section.update!(sis_source_id: "MTS2", sis_batch_id: prior.id)
      s1 = User.create!(name: "MT Active", workflow_state: "registered")
      s1.pseudonyms.create!(account:, unique_id: "mt-s1", sis_user_id: "MTS1U")
      s2 = User.create!(name: "MT Completed", workflow_state: "registered")
      s2.pseudonyms.create!(account:, unique_id: "mt-s2", sis_user_id: "MTS2U")
      s3 = User.create!(name: "MT Inactive", workflow_state: "registered")
      s3.pseudonyms.create!(account:, unique_id: "mt-s3", sis_user_id: "MTS3U")
      c1.enroll_user(s1, "StudentEnrollment", enrollment_state: "active").update!(sis_batch_id: prior.id)
      c2.enroll_user(s1, "StudentEnrollment", enrollment_state: "active").update!(sis_batch_id: prior.id)
      c1.enroll_user(s2, "StudentEnrollment", enrollment_state: "completed").update!(sis_batch_id: prior.id)
      c1.enroll_user(s3, "StudentEnrollment", enrollment_state: "inactive").update!(sis_batch_id: prior.id)
      entries = {}
      entries["terms.csv"] = "term_id,name,status\nMT1,Term 1,active\nMT2,Term 2,active\n" unless modes.include?("mt_missing")
      entries["courses.csv"] = if modes.include?("mt_completed") || modes.include?("mt_inactive")
        "course_id,short_name,long_name,account_id,term_id,status\nMTC1,MTC1,MT Course 1,,MT1,active\n"
      else
        "course_id,short_name,long_name,account_id,term_id,status\n"
      end
      entries["enrollments.csv"] = "course_id,user_id,role,status\n"
      zips[:multiterm_bundle] = entries
    end
    if modes.include?("crossroot")
      account2 = Account.create!(name: "Trusted Root")
      xu = User.create!(name: "Cross Root User", workflow_state: "registered")
      xu.pseudonyms.create!(account: account2, unique_id: "xu-login", sis_user_id: "XU", integration_id: "XINT")
      xu_del = User.create!(name: "Cross Root Deleted", workflow_state: "registered")
      xu_del.pseudonyms.create!(account: account2, unique_id: "xu-del-login", sis_user_id: "XU_DEL", workflow_state: "deleted")
      lu = User.create!(name: "Local User", workflow_state: "registered")
      lu.pseudonyms.create!(account:, unique_id: "same-login", sis_user_id: "LU", integration_id: "LINT")
      account.authentication_providers.create!(auth_type: "google")
      Course.create!(account:, name: "Cross Course", course_code: "XC", workflow_state: "available", sis_source_id: "XC")
      if modes.include?("crossroot_mapped")
        Setting.set("sis_cross_root_accounts", { "trusted.example.edu" => account2.id }.to_json)
      end
      files[:cross_users] = "user_id,login_id,first_name,last_name,integration_id,status\nCLASH,clash-login,Clash,User,LINT,active"
      files[:cross_logins] = [
        "user_id,login_id,existing_user_id,existing_integration_id,existing_canvas_user_id,root_account,authentication_provider_id",
        "LU_G,same-login,LU,,,,google",
        "LU_BAD,bad-login,LU,WRONG,,,",
        "LU_NAN,nan-login,,,not-an-id,,",
        "XU_ALT,xu-alt,XU,,,trusted.example.edu,"
      ].join("\n")
      files[:cross_enrollments] = [
        "course_id,root_account,user_id,role,status",
        "XC,trusted.example.edu,XU,teacher,active",
        "XC,trusted.example.edu,XU_DEL,teacher,active"
      ].join("\n")
      files[:cross_admins] = [
        "user_id,account_id,role,status,root_account",
        "XU,,AccountAdmin,active,trusted.example.edu"
      ].join("\n")
    end
    if modes.include?("zip_stream")
      zips[:zip_multi] = {
        "__MACOSX/._terms.csv" => "junk",
        ".DS_Store" => "junk",
        "readme.txt" => "hello",
        "accounts.csv" => "account_id,parent_account_id,name,status\nZA,,Zip Dept,active\n",
        "terms.csv" => "term_id,name,status\nZT1,Zip Term 1,active\nZT2,Zip Term 2,active\n",
        "users.csv" => "user_id,login_id,password,first_name,last_name,status\nZU1,zip-user,secret123,Zoe,Zip,active\n"
      }
      zips[:zip_remaster] = {
        "terms.csv" => "term_id,name,status\nZX,Zip Summer,active\nZY,Zip Fall,active\n"
      }
      zips[:zip_diff] = {
        "terms.csv" => "term_id,name,status\nZX,Zip Summer 2,active\nZZ,Zip Spring,active\n"
      }
    end
    Dir.mktmpdir do |dir|
      total_inputs = files.length + zips.length
      files.each_with_index do |(name, contents), index|
        path = File.join(dir, "#{name}.csv")
        File.write(path, "#{contents}\n")
        file = Canvas::UploadedFile.new(path, "text/csv")
        batch = SisBatch.create_with_attachment(account, "instructure_csv", file) do |b|
          b.user = batch_user if batch_user
          if name == :parallel && modes.include?("end_work")
            b.batch_mode = true
            b.batch_mode_term = account.default_enrollment_term
          end
          if name.to_s.start_with?("cleanup_")
            b.batch_mode = true
            b.batch_mode_term = term
            b.change_threshold = 0 if modes.include?("threshold")
          end
          b.created_at = Time.now.utc - (total_inputs - index).seconds
          b.enable_diffing("terms-test", name == :remaster) if %i[remaster diff].include?(name)
        end
        puts "INPUT=#{[name, batch.id, batch.attachment.id, batch.attachment.full_filename].to_json}"
      end
      zips.each_with_index do |(name, entries), zidx|
        path = File.join(dir, "#{name}.zip")
        Zip::File.open(path, create: true) do |zf|
          entries.each { |ename, content| zf.get_output_stream(ename) { |s| s.write(content) } }
        end
        file = Canvas::UploadedFile.new(path, "application/zip")
        batch = SisBatch.create_with_attachment(account, "instructure_csv", file) do |b|
          b.user = batch_user if batch_user
          if name == :multiterm_bundle
            b.batch_mode = true
            b.options = (b.options || {}).merge(multi_term_batch_mode: true)
            b.options[:batch_mode_enrollment_drop_status] = "completed" if modes.include?("mt_completed")
            b.options[:batch_mode_enrollment_drop_status] = "inactive" if modes.include?("mt_inactive")
          end
          b.enable_diffing("zip-terms-test", name == :zip_remaster) if %i[zip_remaster zip_diff].include?(name)
          b.created_at = Time.now.utc - (total_inputs - files.length - zidx).seconds
        end
        puts "INPUT=#{[name, batch.id, batch.attachment.id, batch.attachment.full_filename].to_json}"
      end
    end
    SisBatch.queue_job_for_account(account)
    job = Delayed::Job.where(tag: "SisBatch.process_all_for_account").order(:id).last
    puts "JOBS=#{[[job.id, job.tag]].to_json}"
    sequences = ApplicationRecord.connection.select_rows("SELECT sequencename,last_value FROM pg_sequences WHERE schemaname='public' AND last_value IS NOT NULL")
    puts "SEQUENCES=#{sequences.to_json}"
    # Save the seed here. A fresh runner observes after-commit callbacks.
    next if modes.include?("seed")
  end
  Delayed::Worker.define_singleton_method(:current_job) { job }
  job.invoke_job
  job.destroy!
  if modes.include?("drain")
    while (followup = Delayed::Job.where(tag: %w[SIS::CSV::ImportRefactored#run_parallel_importer SisBatch#do_batch_end_work]).order(:id).first)
      puts "FOLLOWUP=#{[followup.id, followup.tag].to_json}"
      Delayed::Worker.define_singleton_method(:current_job) { followup }
      followup.invoke_job
      followup.destroy!
    end
  end
  account.sis_batches.order(:id).each do |b|
    puts "BATCH=#{[b.id, b.workflow_state, b.data[:error_message], b.processing_warnings, b.processing_errors, b.data[:counts]&.reject { |_, n| n.zero? }].to_json}"
  end
  Attachment.where(context_type: "SisBatch", context_id: account.sis_batches.select(:id)).each do |att|
    puts "FILE=#{[att.id, att.filename, Base64.strict_encode64(File.binread(att.full_filename))].to_json}"
  end
  tables = %w[accounts account_users users pseudonyms communication_channels abstract_courses courses course_sections enrollment_terms
              enrollments enrollment_states temporary_enrollment_pairings scores groups group_categories group_memberships user_observers
              user_account_associations course_account_associations attachments sis_batches parallel_importers
              sis_batch_roll_back_data sis_batch_errors institutional_tags institutional_tag_categories institutional_tag_associations progresses delayed_jobs failed_jobs messages]
  result = tables.to_h do |table|
    conn = %w[delayed_jobs failed_jobs].include?(table) ? Delayed::Job.connection : ApplicationRecord.connection
    [table, conn.select_value("SELECT COALESCE(jsonb_agg(t ORDER BY to_jsonb(t)),'[]') FROM public.#{table} t")]
  end
  puts "RESULT=#{result.to_json}"
end
