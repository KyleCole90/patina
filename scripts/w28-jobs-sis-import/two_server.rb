# Two-server Switchman SIS import oracle.
# Runs against a login PostgreSQL server (shard 1, default) and a remote
# PostgreSQL server (shard 2, database_server_id="remote15").
raise unless Rails.env.test? && ENV.fetch("CANVAS_DATABASE_TEST") == "canvas_test_15"
require "timecop"
require "base64"
require "tmpdir"
require "json"

modes = ENV.fetch("SIS_TWO_SERVER_MODES", "").split(",")
remote = Shard.find_by!(database_server_id: "remote15")

Timecop.freeze(Time.utc(2026, 12, 1)) do
  if modes.include?("resume")
    job = Delayed::Job.where(tag: "SisBatch.process_all_for_account").order(:id).last!
    remote_account = remote.activate { job.payload_object.args.first }
  else
    Account.default
    Account.site_admin
    home_root = Account.create!(name: "Home Root")
    home_user = User.create!(name: "Home User", workflow_state: "registered")
    home_user.pseudonyms.create!(account: home_root, unique_id: "home-user", sis_user_id: "HOME_U")

    remote_account = remote.activate do
      Account.create!(name: "Remote SIS Root")
    end

    files = {
      accounts: "account_id,parent_account_id,name,status\nRA,,Remote Dept,active",
      terms: "term_id,name,status\nRT,\"Remote Winter, 2026\",active",
      courses: "course_id,short_name,long_name,account_id,term_id,status\nRC,RCS,Remote Computing,RA,RT,active",
      sections: "section_id,course_id,name,status\nRS,RC,Remote Sec,active",
      users: "user_id,login_id,first_name,last_name,status\nRU,remote-stu,Rami,Noor,active",
      enrollments: "course_id,user_id,role,section_id,status\nRC,RU,student,RS,active",
      change_sis_id: "old_id,new_id,type\nRT,RT2,term",
      remaster: "term_id,name,status\nRX,Remote Summer,active\nRY,Remote Fall,active",
      diff: "term_id,name,status\nRX,Remote Summer 2,active\nRZ,Remote Spring,active",
      invalid: "term_id,name,status\n,Missing,active\nRT3,Bad,nope"
    }

    remote.activate do
      Dir.mktmpdir do |dir|
        files.each_with_index do |(name, contents), index|
          path = File.join(dir, "#{name}.csv")
          File.write(path, "#{contents}\n")
          file = Canvas::UploadedFile.new(path, "text/csv")
          batch = SisBatch.create_with_attachment(remote_account, "instructure_csv", file) do |b|
            b.created_at = Time.now.utc - (files.length - index).seconds
            b.enable_diffing("remote-terms", name == :remaster) if %i[remaster diff].include?(name)
          end
          puts "INPUT=#{[name, batch.id, batch.attachment.id, batch.attachment.full_filename].to_json}"
        end
      end
      SisBatch.queue_job_for_account(remote_account)
    end
    job = Delayed::Job.where(tag: "SisBatch.process_all_for_account").order(:id).last!
    puts "SHARDS=#{[Shard.default.id, remote.id, remote_account.id, remote_account.global_id].to_json}"
    puts "JOBS=#{[[job.id, job.tag, job.shard_id]].to_json}"
    login_seq = Shard.default.activate do
      ApplicationRecord.connection.select_rows("SELECT sequencename,last_value FROM pg_sequences WHERE schemaname='public' AND last_value IS NOT NULL")
    end
    remote_seq = remote.activate do
      ApplicationRecord.connection.select_rows("SELECT sequencename,last_value FROM pg_sequences WHERE schemaname='public' AND last_value IS NOT NULL")
    end
    puts "LOGIN_SEQUENCES=#{login_seq.to_json}"
    puts "REMOTE_SEQUENCES=#{remote_seq.to_json}"
    next if modes.include?("seed")
  end

  Delayed::Worker.define_singleton_method(:current_job) { job }
  job.invoke_job
  job.destroy!

  remote.activate do
    remote_account.sis_batches.order(:id).each do |b|
      puts "BATCH=#{[b.id, b.workflow_state, b.data[:error_message], b.processing_warnings, b.processing_errors, b.data[:counts]&.reject { |_, n| n.zero? }].to_json}"
    end
    Attachment.where(context_type: "SisBatch", context_id: remote_account.sis_batches.select(:id)).order(:id).each do |att|
      puts "FILE=#{[att.id, att.filename, att.full_filename, Base64.strict_encode64(File.binread(att.full_filename))].to_json}"
    end
  end

  remote_tables = %w[accounts account_users users pseudonyms communication_channels courses course_sections enrollment_terms
                     enrollments enrollment_states user_account_associations course_account_associations attachments
                     sis_batches parallel_importers sis_batch_roll_back_data sis_batch_errors]
  remote_result = remote.activate do
    remote_tables.to_h do |table|
      [table, ApplicationRecord.connection.select_value("SELECT COALESCE(jsonb_agg(t ORDER BY to_jsonb(t)),'[]') FROM public.#{table} t")]
    end
  end
  login_tables = %w[delayed_jobs failed_jobs]
  login_result = Shard.default.activate do
    login_tables.to_h do |table|
      [table, Delayed::Job.connection.select_value("SELECT COALESCE(jsonb_agg(t ORDER BY to_jsonb(t)),'[]') FROM public.#{table} t")]
    end
  end
  puts "REMOTE_RESULT=#{remote_result.to_json}"
  puts "LOGIN_RESULT=#{login_result.to_json}"
end
