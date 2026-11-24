# Drains all pending Delayed::Jobs via Ruby and prints normalized end states.
require "delayed/testing"
require "json"

before_jobs = Delayed::Job.count
Delayed::Testing.drain
failed = Delayed::Backend::ActiveRecord::Job::Failed.order(:id).pluck(:tag, :last_error).map { |t, e| [t, e.to_s.lines.first&.strip] }
puts({
  before_jobs: before_jobs,
  remaining: Delayed::Job.count,
  failed: failed,
  cm_states: ContentMigration.order(:id).pluck(:migration_type, :workflow_state),
  ce_states: ContentExport.order(:id).pluck(:export_type, :workflow_state),
  mm_states: MasterCourses::MasterMigration.order(:id).pluck(:workflow_state),
  epub_states: EpubExport.order(:id).pluck(:workflow_state),
}.to_json)
