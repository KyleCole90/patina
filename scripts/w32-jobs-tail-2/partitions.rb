# Partitions for the frozen gate time (2026-06-15): CanvasPartman otherwise
# creates them inside a case's transaction and the connection is lost.
require "timecop"
Timecop.freeze(Time.iso8601("2026-06-15T12:00:00Z")) do
  [Auditors::ActiveRecord::Partitioner, Quizzes::QuizSubmissionEventPartitioner, Messages::Partitioner,
   SimplyVersioned::Partitioner].each { |p| p.process rescue puts("PARTITION_FAIL #{p}: #{$!.message}") }
end
puts "SEED_OK partitions"
