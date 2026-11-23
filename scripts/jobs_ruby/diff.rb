# frozen_string_literal: true

# Gates 1, 2, and 3 for crates/jobs/src/ruby.rs:
#   Gate 1: Ruby-vs-Rust differential across 19 job shapes, comparing all 22
#           columns of `delayed_jobs` (normalizing only `id` and unpinned
#           `created_at`/`updated_at`/`run_at` timestamps).
#   Gate 2: Real `Delayed::Worker.new.run` executes Rust-enqueued jobs vs
#           Rails-enqueued jobs from identical starting DB states and compares
#           every affected table row to prove identical end states.
#   Gate 3: Negative control (bogus method name fails Gate 1 byte diff AND
#           fails into `failed_jobs` under `Delayed::Worker.new.run`).

require "json"
require "open3"
require Rails.root.join("spec/support/test_database_utils").to_s

RUST_BIN = ENV.fetch("RUST_ENQUEUE_BIN")
FIXTURE_PATH = ENV.fetch("FIXTURE_PATH")
db_cfg = ActiveRecord::Base.connection_db_config.configuration_hash
DB_URL = format(
  "postgres://%s:%s@%s:%s/%s",
  db_cfg[:username] || "postgres",
  db_cfg[:password].to_s,
  db_cfg[:host] || "postgres",
  db_cfg[:port] || 5432,
  db_cfg[:database]
)

COLUMNS = %w[
  id priority attempts handler last_error queue run_at locked_at failed_at
  locked_by created_at updated_at tag max_attempts strand next_in_strand
  shard_id source max_concurrent expires_at strand_order_override singleton
].freeze

def clean_db!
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
end

def seed_world!
  clean_db!
  root = Account.default
  term = root.enrollment_terms.create!(name: "Fall")
  course = Course.create!(account: root, root_account: root, name: "C1", workflow_state: "available", enrollment_term: term)
  legacy = Course.create!(account: root, root_account: root, name: "Legacy", workflow_state: "available")

  admin = User.create!(name: "Admin")
  root.account_users.create!(user: admin)
  teacher = User.create!(name: "Teacher")
  student = User.create!(name: "Student")
  extra_user = User.create!(name: "Extra")
  [course, legacy].each do |c|
    c.enroll_teacher(teacher, enrollment_state: "active")
    c.enroll_student(student, enrollment_state: "active")
  end
  # Give extra_user a pseudonym so update_root_account_ids has real work to do
  extra_user.pseudonyms.create!(unique_id: "extra@example.com", account: root)

  now = Time.utc(2026, 11, 23, 12, 0, 0)
  a1 = course.assignments.create!(title: "A1", points_possible: 10, due_at: now - 2.days)
  a1.grade_student(student, grade: "8", grader: teacher)

  a2 = legacy.assignments.create!(title: "A2", points_possible: 20, due_at: now - 2.days)
  a2.grade_student(student, grade: "15", grader: teacher)
  a3 = legacy.assignments.create!(title: "A3 Auditable", points_possible: 10, anonymous_grading: true, due_at: now - 1.day)

  set = GradingPeriodGroup.create!(title: "Year", root_account: root, weighted: true)
  term.update!(grading_period_group: set)
  gp1 = set.grading_periods.create!(title: "Q1", start_date: now - 30.days, end_date: now + 5.days, close_date: now + 10.days, weight: 40)
  gp2 = set.grading_periods.create!(title: "Q2", start_date: now + 5.days, end_date: now + 60.days, close_date: now + 65.days, weight: 60)

  cgroup = GradingPeriodGroup.create!(course: legacy)
  lp1 = cgroup.grading_periods.create!(title: "LP1", start_date: now - 10.days, end_date: now + 10.days)

  prog = Progress.create!(context: root, tag: "bulk_enrollment", user: admin)
  att = Attachment.create!(context: course, filename: "export.zip", display_name: "export.zip", content_type: "application/zip")
  err = ErrorReport.create!(subject: "boom", comments: "test", url: "http://example.com")
  msg = Message.create!(to: "student@example.com", from: "canvas@example.com", subject: "hi", body: "hello", user: student, path_type: "email")
  cm = ContentMigration.create!(context: course, migration_type: "course_copy_importer")
  gcat = course.group_categories.create!(name: "Project Groups")
  gcat.groups.create!(name: "Group 1", context: course)

  Setting.set("test_nstrand_num_strands", "3")

  future_run_at = Time.utc(2026, 12, 1, 12, 0, 0)
  future_expires_at = Time.utc(2026, 12, 1, 13, 0, 0)

  fixture = {
    account_id: root.id,
    term_id: term.id,
    course_id: course.id,
    legacy_course_id: legacy.id,
    user_id: extra_user.id,
    student_id: student.id,
    admin_id: admin.id,
    assignment_id: a1.id,
    legacy_assignment_id: a2.id,
    auditable_assignment_id: a3.id,
    group_id: set.id,
    gp1_id: gp1.id,
    gp2_id: gp2.id,
    cgroup_id: cgroup.id,
    lp1_id: lp1.id,
    progress_id: prog.id,
    attachment_id: att.id,
    error_report_id: err.id,
    message_id: msg.id,
    migration_id: cm.id,
    group_category_id: gcat.id,
    future_run_at: future_run_at.iso8601,
    future_expires_at: future_expires_at.iso8601,
    batch_priority: Delayed::LOW_PRIORITY
  }
  File.write(FIXTURE_PATH, JSON.pretty_generate(fixture))

  {
    root:, term:, course:, legacy:, admin:, teacher:, student:, extra_user:,
    a1:, a2:, a3:, set:, gp1:, gp2:, cgroup:, lp1:, prog:, att:, err:, msg:,
    cm:, gcat:, future_run_at:, future_expires_at:
  }
end

def run_rust_case(case_name)
  stdout, stderr, status = Open3.capture3(
    { "DATABASE_URL" => DB_URL },
    RUST_BIN,
    "--fixture", FIXTURE_PATH,
    "--case", case_name
  )
  raise "rust enqueue failed (#{case_name}): #{stderr}" unless status.success?

  JSON.parse(stdout)
end

def fetch_job_rows
  conn = Delayed::Job.connection
  conn.select_all("SELECT #{COLUMNS.join(", ")} FROM public.delayed_jobs ORDER BY id ASC").to_a
end

def normalize_row(row, pin_run_at: false)
  r = row.dup
  r["id"] = "<id>"
  r["created_at"] = "<ts>" unless r["created_at"].nil?
  r["updated_at"] = "<ts>" unless r["updated_at"].nil?
  r["run_at"] = "<ts>" unless pin_run_at || r["run_at"].nil?
  r
end

def diff_rows(rails_rows, rust_rows, pin_run_at: false)
  return ["row count mismatch: rails=#{rails_rows.size} rust=#{rust_rows.size}"] if rails_rows.size != rust_rows.size

  diffs = []
  rails_rows.zip(rust_rows).each_with_index do |(ra, ru), idx|
    na = normalize_row(ra, pin_run_at:)
    nu = normalize_row(ru, pin_run_at:)
    COLUMNS.each do |col|
      next if na[col] == nu[col]

      diffs << "row[#{idx}].#{col}:\n  rails: #{na[col].inspect}\n  rust:  #{nu[col].inspect}"
    end
  end
  diffs
end

def run_all_with_ruby_worker!
  worker = Delayed::Worker.new
  ran = 0
  while Delayed::Job.where(queue: Delayed::Settings.queue, locked_at: nil, next_in_strand: true)
                    .where("run_at <= ?", Time.now.utc).exists?
    before_count = worker.instance_variable_get(:@job_count)
    worker.run
    after_count = worker.instance_variable_get(:@job_count)
    delta = after_count - before_count
    break if delta <= 0

    ran += delta
  end
  ran
end

# ============================================================================
# GATE 1: Ruby-vs-Rust differential across 19 job shapes
# ============================================================================
puts "=== GATE 1: Ruby-vs-Rust delayed_jobs Differential ==="
w = seed_world!

gate1_cases = [
  ["performable_method_ar", false, -> {
    Delayed::Job.enqueue(Delayed::PerformableMethod.new(w[:extra_user], :update_root_account_ids))
  }],
  ["performable_method_class_priority", false, -> {
    Delayed::Job.enqueue(
      Delayed::PerformableMethod.new(ContentZipper, :process_attachment, args: [w[:att]]),
      priority: Delayed::LOW_PRIORITY
    )
  }],
  ["performable_method_module", false, -> {
    Delayed::Job.enqueue(Delayed::PerformableMethod.new(Api, :jsonapi_paginate))
  }],
  ["course_recompute_student_scores", false, -> {
    Delayed::Job.enqueue(
      Delayed::PerformableMethod.new(
        w[:course], :recompute_student_scores_without_send_later,
        args: [nil], kwargs: { grading_period_id: nil, update_all_grading_period_scores: true }
      ),
      max_attempts: 10,
      singleton: "recompute_student_scores:#{w[:course].global_id}"
    )
  }],
  ["enrollment_term_recompute_n_strand", false, -> {
    Delayed::Job.enqueue(
      Delayed::PerformableMethod.new(
        w[:term], :recompute_scores_for_batch,
        args: [w[:course].id, w[:course].id, true]
      ),
      n_strand: "EnrollmentTerm#recompute_scores_for_batch:GradingPeriodGroup:#{w[:set].global_id}",
      priority: Delayed::LOW_PRIORITY
    )
  }],
  ["n_strand_with_setting", false, -> {
    Delayed::Job.enqueue(
      Delayed::PerformableMethod.new(w[:extra_user], :update_root_account_ids),
      n_strand: ["test_nstrand", w[:root].global_id.to_s]
    )
  }],
  ["grading_period_group_cleanup_strand", false, -> {
    Delayed::Job.enqueue(
      Delayed::PerformableMethod.new(
        w[:set], :cleanup_associations_and_recompute_scores,
        kwargs: { updating_user: nil }
      ),
      strand: "GradingPeriodGroup#cleanup_associations_and_recompute_scores:Account#{w[:root].global_id}",
      priority: Delayed::LOW_PRIORITY
    )
  }],
  ["submission_lifecycle_manager_object", false, -> {
    slm = SubmissionLifecycleManager.new(
      w[:legacy],
      [w[:a2].id, w[:a3].id],
      [],
      update_grades: false,
      original_caller: "diff_test",
      executing_user: w[:admin],
      skip_late_policy_applicator: false,
      create_sub_assignment_submissions: true,
      run_late_policy_applicator_for_course: false
    )
    Delayed::Job.enqueue(
      Delayed::PerformableMethod.new(slm, :recompute),
      max_attempts: 10,
      singleton: "cached_due_date:calculator:Course:#{w[:legacy].global_id}:UpdateGrades:0",
      strand: "cached_due_date:calculator:Course:#{w[:legacy].global_id}"
    )
  }],
  ["singleton_use_earliest", true, -> {
    pm = Delayed::PerformableMethod.new(w[:extra_user], :update_root_account_ids)
    Delayed::Job.enqueue(pm, singleton: "diff_singleton_earliest", run_at: w[:future_run_at])
    Delayed::Job.enqueue(pm, singleton: "diff_singleton_earliest", run_at: w[:future_run_at] - 60, on_conflict: :use_earliest)
  }],
  ["singleton_patient", true, -> {
    pm = Delayed::PerformableMethod.new(w[:extra_user], :update_root_account_ids)
    Delayed::Job.enqueue(pm, singleton: "diff_singleton_patient", run_at: w[:future_run_at])
    Delayed::Job.enqueue(pm, singleton: "diff_singleton_patient", run_at: w[:future_run_at] - 60, on_conflict: :patient)
  }],
  ["singleton_overwrite", true, -> {
    pm1 = Delayed::PerformableMethod.new(w[:extra_user], :update_root_account_ids)
    pm2 = Delayed::PerformableMethod.new(w[:student], :update_root_account_ids)
    Delayed::Job.enqueue(pm1, singleton: "diff_singleton_overwrite", run_at: w[:future_run_at])
    Delayed::Job.enqueue(pm2, singleton: "diff_singleton_overwrite", run_at: w[:future_run_at] + 60, on_conflict: :overwrite)
  }],
  ["future_run_at_and_expires_at", true, -> {
    Delayed::Job.enqueue(
      Delayed::PerformableMethod.new(w[:err], :send_to_external),
      run_at: w[:future_run_at],
      expires_at: w[:future_expires_at],
      max_attempts: 5
    )
  }],
  ["progress_work_bulk_update", false, -> {
    w[:prog].update!(delayed_job_id: nil)
    w[:prog].process_job(
      Enrollment::BulkUpdate.new(w[:root], w[:admin]),
      :bulk_enrollment,
      { priority: Delayed::NORMAL_PRIORITY, max_attempts: 1 },
      user_ids: [w[:extra_user].id],
      course_ids: [w[:course].id]
    )
  }],
  ["sis_batch_work", false, -> {
    SisBatch.queue_job_for_account(w[:root])
  }],
  ["message_deliver_worker", true, -> {
    Delayed::Job.enqueue(
      MessageDispatcher::DeliverWorker.new(w[:msg]),
      run_at: w[:future_run_at],
      priority: 25,
      max_attempts: 15
    )
  }],
  ["message_dispatcher_batch", true, -> {
    Delayed::Job.enqueue(
      MessageDispatcher.new(MessageDispatcher, :deliver_batch, args: [[w[:msg]]]),
      run_at: w[:future_run_at],
      priority: 25,
      max_attempts: 15
    )
  }],
  ["migration_worker", false, -> {
    Delayed::Job.enqueue(
      Canvas::Migration::Worker::CourseCopyWorker.new(w[:cm].id),
      priority: Delayed::LOW_PRIORITY,
      strand: "cm_#{w[:cm].id}"
    )
  }],
  ["group_category_assign", false, -> {
    Delayed::Job.enqueue(
      Delayed::PerformableMethod.new(
        w[:gcat], :assign_unassigned_members,
        kwargs: { by_section: false, updating_user: w[:admin] }
      ),
      priority: Delayed::LOW_PRIORITY
    )
  }],
  ["delayed_batch_serial", false, -> {
    Delayed::Batch.serial_batch(priority: Delayed::LOW_PRIORITY) do
      w[:extra_user].delay.update_root_account_ids
      w[:course].delay.recompute_student_scores_without_send_later(
        nil, grading_period_id: nil, update_all_grading_period_scores: true
      )
    end
  }],
]

g1_pass = 0
g1_fail = 0
gate1_cases.each do |name, pin_run_at, rails_fn|
  Delayed::Job.delete_all
  rails_fn.call
  rails_rows = fetch_job_rows
  rails_prog_dj = (name == "progress_work_bulk_update") ? w[:prog].reload.delayed_job_id.present? : nil

  Delayed::Job.delete_all
  w[:prog].update!(delayed_job_id: nil) if name == "progress_work_bulk_update"
  run_rust_case(name)
  rust_rows = fetch_job_rows
  rust_prog_dj = (name == "progress_work_bulk_update") ? w[:prog].reload.delayed_job_id.present? : nil

  diffs = diff_rows(rails_rows, rust_rows, pin_run_at:)
  if name == "progress_work_bulk_update" && rails_prog_dj != rust_prog_dj
    diffs << "progress.delayed_job_id present mismatch: rails=#{rails_prog_dj} rust=#{rust_prog_dj}"
  end
  if diffs.empty?
    g1_pass += 1
    puts "  PASS #{name} (#{rust_rows.size} row)"
  else
    g1_fail += 1
    puts "  FAIL #{name}:\n#{diffs.join("\n")}"
  end
end
puts "GATE 1 RESULT: #{g1_pass}/#{gate1_cases.size} identical (#{g1_fail} differ)"

# ============================================================================
# GATE 2: Real Ruby Delayed::Worker.new.run execution to identical end state
# ============================================================================
puts "\n=== GATE 2: Ruby Delayed::Worker.new.run End-State Parity ==="

def snapshot_worker_state(w)
  {
    user_root_account_ids: User.find(w[:extra_user].id).root_account_ids,
    course_scores: Score.where(enrollment_id: Enrollment.where(course_id: w[:course].id).select(:id))
                        .order(:grading_period_id, :course_score)
                        .pluck(:course_score, :grading_period_id, :current_score, :final_score, :workflow_state),
    legacy_scores: Score.where(enrollment_id: Enrollment.where(course_id: w[:legacy].id).select(:id))
                        .order(:grading_period_id, :course_score)
                        .pluck(:course_score, :grading_period_id, :current_score, :final_score, :workflow_state),
    submissions: Submission.where(course_id: [w[:course].id, w[:legacy].id])
                           .order(:assignment_id, :user_id)
                           .pluck(:assignment_id, :user_id, :grading_period_id, :cached_due_date),
    gp_states: GradingPeriod.where(grading_period_group_id: w[:set].id).order(:id).pluck(:title, :workflow_state),
    term_group_id: EnrollmentTerm.find(w[:term].id).grading_period_group_id,
    extra_enrolled: Enrollment.where(course_id: w[:course].id, user_id: w[:extra_user].id, workflow_state: "active").exists?,
    progress_state: Progress.find(w[:prog].id).slice(:workflow_state, :completion),
    failed_count: Delayed::Job::Failed.count,
    remaining_jobs: Delayed::Job.count
  }
end

gate2_cases = [
  ["performable_method_ar", ->(w) {
    User.where(id: w[:extra_user].id).update_all(root_account_ids: [])
  }, ->(w) {
    Delayed::Job.enqueue(Delayed::PerformableMethod.new(w[:extra_user], :update_root_account_ids))
  }],
  ["course_recompute_student_scores", ->(w) {
    Score.where(enrollment_id: Enrollment.where(course_id: w[:course].id).select(:id)).update_all(current_score: 0.0, final_score: 0.0)
  }, ->(w) {
    Delayed::Job.enqueue(
      Delayed::PerformableMethod.new(
        w[:course], :recompute_student_scores_without_send_later,
        args: [nil], kwargs: { grading_period_id: nil, update_all_grading_period_scores: true }
      ),
      max_attempts: 10,
      singleton: "recompute_student_scores:#{w[:course].global_id}"
    )
  }],
  ["submission_lifecycle_manager_object", ->(w) {
    Submission.where(course_id: w[:legacy].id).update_all(grading_period_id: nil, cached_due_date: nil)
  }, ->(w) {
    slm = SubmissionLifecycleManager.new(
      w[:legacy], [w[:a2].id, w[:a3].id], [],
      update_grades: false, original_caller: "diff_test", executing_user: w[:admin],
      skip_late_policy_applicator: false, create_sub_assignment_submissions: true,
      run_late_policy_applicator_for_course: false
    )
    Delayed::Job.enqueue(
      Delayed::PerformableMethod.new(slm, :recompute),
      max_attempts: 10,
      singleton: "cached_due_date:calculator:Course:#{w[:legacy].global_id}:UpdateGrades:0",
      strand: "cached_due_date:calculator:Course:#{w[:legacy].global_id}"
    )
  }],
  ["enrollment_term_recompute_n_strand", ->(w) {
    Score.where(enrollment_id: Enrollment.where(course_id: w[:course].id).select(:id)).update_all(current_score: 0.0, final_score: 0.0)
    Submission.where(course_id: w[:course].id).update_all(grading_period_id: nil)
  }, ->(w) {
    Delayed::Job.enqueue(
      Delayed::PerformableMethod.new(w[:term], :recompute_scores_for_batch, args: [w[:course].id, w[:course].id, true]),
      n_strand: "EnrollmentTerm#recompute_scores_for_batch:GradingPeriodGroup:#{w[:set].global_id}",
      priority: Delayed::LOW_PRIORITY
    )
  }],
  ["grading_period_group_cleanup_strand", ->(w) {
    GradingPeriodGroup.where(id: w[:set].id).update_all(workflow_state: "deleted")
  }, ->(w) {
    Delayed::Job.enqueue(
      Delayed::PerformableMethod.new(w[:set], :cleanup_associations_and_recompute_scores, kwargs: { updating_user: nil }),
      strand: "GradingPeriodGroup#cleanup_associations_and_recompute_scores:Account#{w[:root].global_id}",
      priority: Delayed::LOW_PRIORITY
    )
  }],
  ["progress_work_bulk_update", ->(_w) {}, ->(w) {
    w[:prog].process_job(
      Enrollment::BulkUpdate.new(w[:root], w[:admin]),
      :bulk_enrollment,
      { priority: Delayed::NORMAL_PRIORITY, max_attempts: 1 },
      user_ids: [w[:extra_user].id],
      course_ids: [w[:course].id]
    )
  }],
  ["delayed_batch_serial", ->(w) {
    User.where(id: w[:extra_user].id).update_all(root_account_ids: [])
    Score.where(enrollment_id: Enrollment.where(course_id: w[:course].id).select(:id)).update_all(current_score: 0.0, final_score: 0.0)
  }, ->(w) {
    Delayed::Batch.serial_batch(priority: Delayed::LOW_PRIORITY) do
      w[:extra_user].delay.update_root_account_ids
      w[:course].delay.recompute_student_scores_without_send_later(
        nil, grading_period_id: nil, update_all_grading_period_scores: true
      )
    end
  }],
]

g2_pass = 0
g2_fail = 0
gate2_cases.each do |name, prep_fn, rails_fn|
  # Run 1: Rails enqueue -> Delayed::Worker.new.run
  w1 = seed_world!
  prep_fn.call(w1)
  Delayed::Job.delete_all
  Delayed::Job::Failed.delete_all
  rails_fn.call(w1)
  rails_ran = run_all_with_ruby_worker!
  rails_state = snapshot_worker_state(w1)

  # Run 2: Rust enqueue -> Delayed::Worker.new.run
  w2 = seed_world!
  prep_fn.call(w2)
  Delayed::Job.delete_all
  Delayed::Job::Failed.delete_all
  run_rust_case(name)
  rust_ran = run_all_with_ruby_worker!
  rust_state = snapshot_worker_state(w2)

  # Normalize IDs inside snapshot (world seeds fresh sequential IDs each time,
  # so map grading_period_id / assignment_id / user_id / term_group_id by presence/offset)
  norm_state = lambda do |st, ww|
    id_map = {
      ww[:a1].id => :a1, ww[:a2].id => :a2, ww[:a3].id => :a3,
      ww[:student].id => :student, ww[:extra_user].id => :extra,
      ww[:gp1].id => :gp1, ww[:gp2].id => :gp2, ww[:lp1].id => :lp1,
      ww[:set].id => :set, ww[:root].id => :root
    }
    st.merge(
      user_root_account_ids: Array(st[:user_root_account_ids]).map { |x| id_map[x.to_i] || x },
      course_scores: st[:course_scores].map { |cs, gp, cur, fin, ws| [cs, id_map[gp] || gp, cur, fin, ws] },
      legacy_scores: st[:legacy_scores].map { |cs, gp, cur, fin, ws| [cs, id_map[gp] || gp, cur, fin, ws] },
      submissions: st[:submissions].map { |aid, uid, gp, due| [id_map[aid] || aid, id_map[uid] || uid, id_map[gp] || gp, due&.to_i] },
      term_group_id: id_map[st[:term_group_id]] || st[:term_group_id]
    )
  end

  ns1 = norm_state.call(rails_state, w1)
  ns2 = norm_state.call(rust_state, w2)
  if ns1 == ns2 && rust_ran >= 1 && rust_state[:failed_count] == 0
    g2_pass += 1
    puts "  PASS #{name} (rails_ran=#{rails_ran}, rust_ran=#{rust_ran}, failed=0)"
  else
    g2_fail += 1
    puts "  FAIL #{name} (rails_ran=#{rails_ran}, rust_ran=#{rust_ran}):"
    ns1.each_key do |k|
      puts "    #{k}: rails=#{ns1[k].inspect} vs rust=#{ns2[k].inspect}" if ns1[k] != ns2[k]
    end
  end
end
puts "GATE 2 RESULT: #{g2_pass}/#{gate2_cases.size} identical end states (#{g2_fail} differ)"

# ============================================================================
# GATE 3: Negative control
# ============================================================================
puts "\n=== GATE 3: Negative Control ==="
w3 = seed_world!
Delayed::Job.delete_all
Delayed::Job::Failed.delete_all
Delayed::Job.enqueue(Delayed::PerformableMethod.new(w3[:extra_user], :update_root_account_ids))
rails_nc_rows = fetch_job_rows
Delayed::Job.delete_all
run_rust_case("negative_control_bad_tag")
rust_nc_rows = fetch_job_rows
nc_diffs = diff_rows(rails_nc_rows, rust_nc_rows)
run_all_with_ruby_worker!
nc_failed = Delayed::Job::Failed.last
nc_caught_diff = !nc_diffs.empty?
nc_caught_worker = nc_failed.present? && nc_failed.last_error.to_s.include?("no_such_method_for_negative_control")
puts "  Gate 1 diff caught mutation: #{nc_caught_diff} (#{nc_diffs.size} differing columns)"
puts "  Gate 2 worker rejected mutation into failed_jobs: #{nc_caught_worker} (#{nc_failed&.last_error&.lines&.first&.strip})"

exit((g1_fail == 0 && g2_fail == 0 && nc_caught_diff && nc_caught_worker) ? 0 : 1)
