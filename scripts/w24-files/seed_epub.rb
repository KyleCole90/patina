# frozen_string_literal: true

# Run after seed.rb's cases: allows ePub export at the root (seed.rb's epub
# cases need it off) and adds an export with no job progress.
require "json"

raise "gate requires slot 13" unless ActiveRecord::Base.connection.current_database == "canvas_test_13"
root = Account.default
root.allow_feature!(:epub_export)
course = Course.where(name: "Folders").order(:id).last
teacher = course.teachers.first
ce = course.content_exports.create!(user: teacher, export_type: "common_cartridge", workflow_state: "created")
ep = EpubExport.create!(course:, user: teacher, content_export: ce)
Progress.where(context: ep).delete_all
p = teacher.pseudonyms.first
puts({ root: root.id, course: course.id, teacher: teacher.id, teacher_p: p.id, epub: ep.id }.to_json)
