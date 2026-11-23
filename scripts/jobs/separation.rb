# frozen_string_literal: true

# Ruby's half of the queue-separation proof (the Rust half is the
# `rust_never_claims_ruby_jobs` test in crates/jobs): with a Rust job and a
# Ruby job both ready, `run_jobs` (Delayed::Testing.drain) runs the Ruby one
# and never claims the Rust one. Run on a slot DB:
#   docker compose run --rm -e RAILS_ENV=test -e CANVAS_DATABASE_TEST=canvas_test_2 \
#     web bin/rails runner rust/scripts/jobs/separation.rb
require "delayed/testing"

rust = Delayed::Job.create!(
  handler: '--- !rust {"kind":"accessibility_course_scan","progress_id":0}',
  queue: "rust_queue", tag: "Accessibility::CourseScanService.scan", run_at: 1.minute.ago, priority: 0
)
user = User.create!(name: "separation probe")
ruby = Delayed::Job.enqueue(Delayed::PerformableMethod.new(user, :update_root_account_ids), priority: 0)
Delayed::Testing.drain
rust.reload
ran_ruby = !Delayed::Job.exists?(ruby.id)
puts "ruby job ran: #{ran_ruby}"
puts "rust job untouched: #{rust.locked_by.nil? && rust.attempts.zero?} (queue #{rust.queue})"
puts "rust handler would not run in Ruby: #{!YAML.unsafe_load(rust.handler).respond_to?(:perform)}"
rust.destroy
user.destroy_permanently!
exit((ran_ruby && rust.locked_by.nil?) ? 0 : 1)
