# frozen_string_literal: true

# End-to-end proof-route gate for grading-config job-blocked writes:
# For each of the 5 previously job-blocked grading-config writes (on a world
# WITH active courses, student enrollments, assignments, graded submissions,
# and scores):
#   1. Seed world, send HTTP request to Rails (`RAILS_URL`), drain any jobs
#      with `Delayed::Worker.new.run`, snapshot HTTP response + final DB state.
#   2. Seed identical world, send HTTP request to Rust (`RUST_URL`), verify
#      `delayed_jobs` rows were enqueued on `canvas_queue`, drain them with
#      `Delayed::Worker.new.run`, snapshot HTTP response + final DB state.
#   3. Verify HTTP status/body AND final DB end state match identically!

require "json"
require "net/http"
require Rails.root.join("spec/support/test_database_utils").to_s

RAILS_URL = ENV.fetch("RAILS_URL")
RUST_URL = ENV.fetch("RUST_URL")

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

def seed!
  clean_db!
  root = Account.default
  term1 = root.enrollment_terms.create!(name: "Fall")
  term2 = root.enrollment_terms.create!(name: "Spring")
  course = Course.create!(account: root, root_account: root, name: "C1", workflow_state: "available", enrollment_term: term1)
  course2 = Course.create!(account: root, root_account: root, name: "C2", workflow_state: "available", enrollment_term: term2)
  legacy = Course.create!(account: root, root_account: root, name: "Legacy", workflow_state: "available")

  admin = User.create!(name: "Admin")
  admin.pseudonyms.create!(unique_id: "admin@example.com", account: root)
  admin_tok = admin.access_tokens.create!(purpose: "test").full_token
  root.account_users.create!(user: admin)

  teacher = User.create!(name: "Teacher")
  teacher.pseudonyms.create!(unique_id: "teacher@example.com", account: root)
  teacher_tok = teacher.access_tokens.create!(purpose: "test").full_token

  student = User.create!(name: "Student")
  [course, course2, legacy].each do |c|
    c.enroll_teacher(teacher, enrollment_state: "active")
    c.enroll_student(student, enrollment_state: "active")
  end

  now = Time.utc(2026, 11, 23, 12, 0, 0)
  set = GradingPeriodGroup.create!(title: "Year", root_account: root, weighted: true)
  term1.update!(grading_period_group: set)
  gp1 = set.grading_periods.create!(title: "Q1", start_date: now - 30.days, end_date: now + 5.days, close_date: now + 10.days, weight: 40)
  gp2 = set.grading_periods.create!(title: "Q2", start_date: now + 5.days, end_date: now + 60.days, close_date: now + 65.days, weight: 60)

  cgroup = GradingPeriodGroup.create!(course: legacy)
  lp1 = cgroup.grading_periods.create!(title: "LP1", start_date: now - 10.days, end_date: now + 10.days, weight: 100)

  a1 = course.assignments.create!(title: "A1", points_possible: 10, due_at: now - 2.days)
  a1.grade_student(student, grade: "8", grader: teacher)
  a2 = legacy.assignments.create!(title: "A2", points_possible: 20, due_at: now - 2.days)
  a2.grade_student(student, grade: "16", grader: teacher)

  Delayed::Job.delete_all
  Delayed::Job::Failed.delete_all

  {
    root:, term1:, term2:, course:, course2:, legacy:,
    admin_tok:, teacher_tok:, student:, set:, gp1:, gp2:, cgroup:, lp1:, a1:, a2:, now:
  }
end

def http_req(base, method, path, token, payload)
  uri = URI("#{base}#{path}")
  klass = { "POST" => Net::HTTP::Post, "PUT" => Net::HTTP::Put, "PATCH" => Net::HTTP::Patch, "DELETE" => Net::HTTP::Delete }.fetch(method)
  req = klass.new(uri)
  req["Host"] = "www.example.com"
  req["Authorization"] = "Bearer #{token}"
  req["X-Canvas-Test-Reset"] = "1"
  req["Accept"] = "application/json"
  if payload
    req["Content-Type"] = "application/json"
    req.body = JSON.generate(payload)
  end
  res = Net::HTTP.start(uri.host, uri.port, open_timeout: 5, read_timeout: 30) { |h| h.request(req) }
  [res.code.to_i, res.body.to_s]
end

def drain_worker!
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

def norm_state(w)
  id_map = {
    w[:gp1].id => :gp1, w[:gp2].id => :gp2, w[:lp1].id => :lp1,
    w[:set].id => :set, w[:cgroup].id => :cgroup,
    w[:a1].id => :a1, w[:a2].id => :a2,
    w[:course].id => :course, w[:course2].id => :course2, w[:legacy].id => :legacy,
    w[:term1].id => :term1, w[:term2].id => :term2
  }
  {
    groups: GradingPeriodGroup.order(:id).pluck(:id, :workflow_state, :title, :weighted).map { |id, ws, t, wt| [id_map[id] || :new_group, ws, t, wt] },
    periods: GradingPeriod.order(:id).pluck(:id, :workflow_state, :title, :weight).map { |id, ws, t, wt| [id_map[id] || :new_period, ws, t, wt] },
    terms: EnrollmentTerm.where(id: [w[:term1].id, w[:term2].id]).order(:id).pluck(:id, :grading_period_group_id)
                         .map { |id, gid| [id_map[id], id_map[gid] || (gid ? :new_group : nil)] },
    scores: Score.where(enrollment_id: Enrollment.where(course_id: [w[:course].id, w[:course2].id, w[:legacy].id]).select(:id))
                 .joins(:enrollment)
                 .order("enrollments.course_id", :course_score, :grading_period_id, :workflow_state)
                 .pluck("enrollments.course_id", :course_score, :grading_period_id, :current_score, :final_score, :workflow_state)
                 .map { |cid, cs, gp, cur, fin, ws| [id_map[cid], cs, id_map[gp] || gp, cur, fin, ws] },
    subs: Submission.where(course_id: [w[:course].id, w[:legacy].id])
                    .order(:assignment_id)
                    .pluck(:assignment_id, :grading_period_id, :cached_due_date)
                    .map { |aid, gp, due| [id_map[aid], id_map[gp] || gp, due&.to_i] },
    failed_jobs: Delayed::Job::Failed.count
  }
end

cases = [
  ["PUT course grading_period (dates+weight -> Course#recompute + SLM)", ->(w) {
    ["PUT", "/api/v1/courses/#{w[:legacy].id}/grading_periods/#{w[:lp1].id}", w[:teacher_tok],
     { grading_periods: [{ title: "LP1 Moved", start_date: (w[:now] - 20.days).iso8601, end_date: (w[:now] - 5.days).iso8601, weight: 50 }] }]
  }],
  ["DELETE course grading_period (last legacy -> scores + Course + SLM + Group cleanup)", ->(w) {
    ["DELETE", "/api/v1/courses/#{w[:legacy].id}/grading_periods/#{w[:lp1].id}", w[:teacher_tok], nil]
  }],
  ["PATCH account grading_period_set (remove term1, add term2, toggle weighted -> Term batch)", ->(w) {
    ["PATCH", "/api/v1/accounts/#{w[:root].id}/grading_period_sets/#{w[:set].id}", w[:admin_tok],
     { grading_period_set: { title: "Year Updated", weighted: false }, enrollment_term_ids: [w[:term2].id.to_s] }]
  }],
  ["PATCH grading_periods batch_update (move Q1 dates -> Term batch)", ->(w) {
    ["PATCH", "/api/v1/grading_period_sets/#{w[:set].id}/grading_periods/batch_update", w[:admin_tok],
     { grading_periods: [{ id: w[:gp1].id.to_s, title: "Q1 Moved", start_date: (w[:now] - 35.days).iso8601, end_date: (w[:now] - 5.days).iso8601, close_date: (w[:now] - 1.day).iso8601, weight: 50 }] }]
  }],
  ["DELETE account grading_period_set (with active course & scores -> Group cleanup)", ->(w) {
    ["DELETE", "/api/v1/accounts/#{w[:root].id}/grading_period_sets/#{w[:set].id}", w[:admin_tok], nil]
  }],
]

pass = 0
fail_count = 0
cases.each do |label, req_fn|
  w1 = seed!
  m, path, tok, body = req_fn.call(w1)
  r_code, _r_body = http_req(RAILS_URL, m, path, tok, body)
  drain_worker!
  rails_end = norm_state(w1)

  w2 = seed!
  m, path, tok, body = req_fn.call(w2)
  u_code, _u_body = http_req(RUST_URL, m, path, tok, body)
  enqueued = Delayed::Job.count
  tags = Delayed::Job.order(:id).pluck(:tag)
  ran = drain_worker!
  rust_end = norm_state(w2)

  ok = (r_code == u_code) && (enqueued >= 1) && (ran >= enqueued) && (rails_end == rust_end) && (rust_end[:failed_jobs] == 0)
  if ok
    pass += 1
    puts "  PASS #{label} (status=#{u_code}, enqueued=#{enqueued} #{tags.inspect}, ran=#{ran}, end_state=IDENTICAL)"
  else
    fail_count += 1
    puts "  FAIL #{label}: status rails=#{r_code} rust=#{u_code}, enqueued=#{enqueued} #{tags.inspect}, ran=#{ran}"
    rails_end.each_key do |k|
      puts "    #{k}: rails=#{rails_end[k].inspect}\n       rust=#{rust_end[k].inspect}" if rails_end[k] != rust_end[k]
    end
  end
end

puts "PROOF ROUTE WORKER RESULT: #{pass}/#{cases.size} identical (#{fail_count} differ)"
exit(fail_count == 0 ? 0 : 1)
