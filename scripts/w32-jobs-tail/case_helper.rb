# Shared by cases/*.rb: the world ids (W), frozen time, and the enqueue summary.
require "timecop"
W = JSON.parse(File.read(ARGV[0]), symbolize_names: true)
def gate_case
  Timecop.freeze(Time.iso8601("2026-06-15T12:00:00Z")) do
    Delayed::Job.delete_all
    yield
    puts "CASE_OK jobs=#{Delayed::Job.order(:id).pluck(:tag).join(",")}"
  end
end
