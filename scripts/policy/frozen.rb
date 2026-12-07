# Prelude for the policy world and recorder scripts: the world scripts pipe
# `cat frozen.rb <script.rb>` into `rails runner -`. It freezes the clock so
# the worlds' relative dates (`2.days.ago`, `days(n)`) and Rails' answers
# about them never drift, and keeps the instant in the DB's policy_clock
# table, which the Rust differential tests read as their `now`. Recorded
# against the wall clock, 4 of 7 tests had 8-44 mismatches two weeks later.
require "timecop"

POLICY_NOW = Time.utc(2026, 5, 4, 12)
ActiveRecord::Base.with_connection do |c|
  c.execute("CREATE TABLE IF NOT EXISTS public.policy_clock (now timestamp NOT NULL)")
  recorded = c.select_value("SELECT to_char(now, 'YYYY-MM-DD HH24:MI:SS') FROM public.policy_clock")
  if recorded.nil?
    c.execute("INSERT INTO public.policy_clock VALUES (#{c.quote(POLICY_NOW)})")
  elsif recorded != POLICY_NOW.strftime("%Y-%m-%d %H:%M:%S")
    raise "policy_clock is #{recorded}, not #{POLICY_NOW}: rebuild the world"
  end
end
Timecop.freeze(POLICY_NOW)
# The schema copied from canvas_test has date partitions only for the months
# it was migrated in. An insert into a missing month makes canvas_partman
# open a second connection inside the caller's transaction, which fails, so
# create this month's partitions up front.
[Auditors::ActiveRecord::Partitioner, Messages::Partitioner,
 Quizzes::QuizSubmissionEventPartitioner, SimplyVersioned::Partitioner].each(&:process)
