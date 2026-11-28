# frozen_string_literal: true
require "json"
setup = JSON.parse(File.read(ARGV[0]))

def state(e)
  since = Time.parse(e["since"])
  names = { e["teacher_id"] => "teacher", e["student_id"] => "student", e["course_id"] => "course" }
  %w[t1 t2 t3 t4 t6].each { |k| names[e["#{k}_id"]] = k }
  scrub = ->(s) { s.to_s.gsub(/\b\d{2,}\b/) { |d| names[d.to_i] || "N" }.gsub(/\d{4}-\d\d-\d\d[ T]\d\d:\d\d:\d\d(\.\d+)?( UTC|Z)?/, "<TS>").gsub(/ (r|u)\b/, " <side>") }
  canon = lambda do |v|
    case v
    when Hash then v.transform_keys(&:to_s).except("context_code").transform_values { |x| canon.call(x) }.sort.to_h
    when Array then v.map { |x| canon.call(x) }
    when Time, DateTime, ActiveSupport::TimeWithZone then "<TS>"
    when Integer then names[v] || (v > 99 ? "N" : v)
    when String then scrub.call(v)
    else v
    end
  end
  topics = %w[t1 t2 t3 t4 t6].map do |k|
    t = DiscussionTopic.find(e["#{k}_id"])
    [k, t.title, t.message, t.discussion_type, t.workflow_state, t.locked, t.expanded, t.expanded_locked, t.sort_order,
     t.sort_order_locked, t.allow_rating, t.podcast_enabled, t.delayed_post_at&.iso8601, t.read_attribute(:unlock_at)&.iso8601, t.read_attribute(:delayed_post_at)&.iso8601, t.lock_at&.iso8601, t.todo_date,
     t.edited_at.present? && t.edited_at > since, t.last_reply_at.present? && t.last_reply_at > since,
     names[t.editor_id], t.updated_at > since, t.group_category_id.present?]
  end
  items = %w[t1 t2 t3].map do |k|
    si = StreamItem.find_by(asset_type: "DiscussionTopic", asset_id: e["#{k}_id"])
    [k, si && canon.call(YAML.unsafe_load(si.read_attribute_before_type_cast("data"))), si && si.stream_item_instances.order(:user_id).map { |i| [names[i.user_id], i.workflow_state, i.hidden] }]
  end
  jobs = Delayed::Job.where("handler LIKE ?", "%update_based_on_date%").where("created_at > ?", since).map { |j| scrub.call(j.handler) + j.run_at.to_s.sub(/.*/, "") }.select { |h| %w[t1 t2 t3 t4 t6].any? { |k| h.include?(k) } }.sort
  { topics:, items:, jobs:, course_touched: Course.find(e["course_id"]).updated_at > since }
end

r = state(setup["rails"])
u = state(setup["rust"])
bad = 0
r.each_key do |k|
  if r[k] == u[k]
    puts "DB OK   #{k}"
  else
    bad += 1
    puts "DB DIFF #{k}\n  rails: #{r[k].inspect}\n  rust : #{u[k].inspect}"
  end
end
puts "DB SUMMARY: #{bad} diffs"
exit(bad.zero? ? 0 : 1)
