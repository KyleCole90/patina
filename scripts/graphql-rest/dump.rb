# frozen_string_literal: true

# Prints the rows the wave 6 graphql-rest mutations write, for both twins
# from setup.rb, with ids replaced by their setup key so twin a (Rails)
# and twin b (Rust) compare equal when the writes match. Timestamps are
# dropped: the twins were written at different moments.
# Usage: rails runner dump.rb <setup.json>

require "json"

setup = JSON.parse(File.read(ARGV.fetch(0)))
SKIP = %w[id created_at updated_at].freeze

def names_for(ids)
  map = Hash.new { |h, k| h[k] = [] }
  ids.each do |k, v|
    case v
    when Hash then v.each { |kk, vv| map[vv] << "#{k}.#{kk}" }
    when Array then v.each_with_index { |vv, i| map[vv] << "#{k}[#{i}]" }
    when Integer then map[v] << k
    end
  end
  map
end

# small tables share id values; a column picks the setup keys of its table
HINTS = { "custom_grade_status_id" => "status_", "assignment_group_id" => "assignment_group",
          "user_id" => "user_id", "author_id" => "user_id", "context_id" => "course_id",
          "course_id" => "course", "enrollment_id" => "enrollment", "submission_id" => "submission",
          "root_account_id" => "root_account", "assignment_id" => "assignment" }.freeze

def name_of(num, names, column)
  keys = names.fetch(num, [])
  return num if keys.empty?

  hint = HINTS[column]
  keys = keys.select { |k| hint && k.include?(hint) }.presence || keys
  "<#{keys.sort.join("|")}>"
end

def row(rec, names)
  rec.attributes.except(*SKIP).sort.to_h do |col, v|
    v = v.utc.iso8601 if v.respond_to?(:utc)
    v = if v.is_a?(Integer) && col.end_with?("_id")
          name_of(v, names, col)
        elsif v.is_a?(String) && (m = v.match(/\A([a-z_]+)_(\d+)\z/))
          "#{m[1]}_#{name_of(m[2].to_i, names, "#{m[1]}_id")}" # context_code "course_123"
        else
          v
        end
    [col, v]
  end
end

def dump(ids)
  n = names_for(ids)
  course = Course.find(ids["course_id"])
  root = Account.find(ids["root_account_id"])
  student = User.find(ids["student"]["user_id"])
  ann = DiscussionTopic.find(ids["announcement_id"])
  {
    comment_bank_items: CommentBankItem.where(course:).order(:comment).map { |r| row(r, n) },
    custom_grade_statuses: root.custom_grade_statuses.order(:name).map { |r| row(r, n) },
    scores: Score.where(enrollment_id: ids["student_enrollment_id"]).order(:id).map { |r| row(r, n).except("current_score", "final_score") },
    post_policies: PostPolicy.where(assignment_id: ids["post_policy_assignment_id"]).map { |r| row(r, n) },
    rubrics: Rubric.where(id: ids["rubric_id"]).map { |r| row(r, n) },
    student_user_preferences: [student.preferences.slice(:learner_dashboard_tab_selection, :widget_dashboard_config)],
    student_prefs: UserPreferenceValue.where(user: student).order(:key, :sub_key).map { |r| row(r, n) },
    announcement_participants: ann.discussion_topic_participants.order(:user_id).map { |r| row(r, n) },
    invitations: Enrollment.where(course_id: ids["invite_course_ids"]).order(:course_id).map { |r| row(r, n).slice("course_id", "type", "workflow_state", "user_id") },
    submission_comments: SubmissionComment.where(submission_id: ids["comment_submission_id"]).order(:id).map { |r| row(r, n) },
  }
end

a = dump(setup["a"])
b = dump(setup["b"])
total = 0
same = 0
a.each_key do |table|
  total += 1
  if a[table] == b[table]
    same += 1
    puts "ROWS SAME  #{table} (#{a[table].size} rows)"
  else
    puts "ROWS DIFF  #{table}"
    puts "  rails: #{JSON.generate(a[table])}"
    puts "  rust:  #{JSON.generate(b[table])}"
  end
end
puts "Rows: #{same}/#{total} tables identical"

# undo setup.rb's site admin flags so later spec runs on this slot see defaults
Account.site_admin.reset_feature!(:custom_gradebook_statuses)
Account.site_admin.reset_feature!(:scheduled_feedback_releases)
