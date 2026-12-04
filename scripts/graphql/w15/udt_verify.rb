# frozen_string_literal: true
require "json"
setup = JSON.parse(File.read(ARGV[0]))
KEYS = %w[a1 a2 a3 t4 t5 t6 t7 t8 t9 t10 t11].freeze

def state(e)
  since = Time.parse(e["since"])
  names = { e["teacher_id"] => "teacher", e["student_id"] => "student", e["course_id"] => "course",
            e["att_id"] => "att", e["att0_id"] => "att0",
            e["att1_id"] => "att1", e["att2_id"] => "att2" }
  KEYS.each { |k| names[e["#{k}_id"]] = k }
  scrub = ->(s) { s.to_s.gsub(/\d{4}-\d\d-\d\d[ T]\d\d:\d\d:\d\d(\.\d+)?( UTC|Z|[+-]\d\d:\d\d)?/, "<TS>").gsub(/(?<![\d.])\d{2,}(?![\d.])/) { |d| names[d.to_i] || "N" }.gsub(/ (r|u)\b/, " <side>") }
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
  when_ = ->(t) { t.nil? ? nil : (t > Time.now ? "future" : "past:#{t.utc.iso8601}") }
  topics = KEYS.map do |k|
    t = DiscussionTopic.find(e["#{k}_id"])
    [k, t.title, t.message, t.discussion_type, t.workflow_state, t.locked, t.require_initial_post, t.allow_rating,
     t.only_graders_can_rate, t.podcast_enabled, t.podcast_has_student_posts, t.anonymous_state,
     when_.call(t.read_attribute(:unlock_at)), when_.call(t.read_attribute(:delayed_post_at)), when_.call(t.lock_at), t.todo_date,
     names[t.attachment_id], t.attachment&.locked, t.attachment&.context_type,
     t.edited_at.present? && t.edited_at > since, names[t.editor_id], t.updated_at > since]
  end
  items = KEYS.map do |k|
    si = StreamItem.find_by(asset_type: "DiscussionTopic", asset_id: e["#{k}_id"])
    [k, si && canon.call(YAML.unsafe_load(si.read_attribute_before_type_cast("data"))), si && si.stream_item_instances.order(:user_id).map { |i| [names[i.user_id], i.workflow_state, i.hidden] }]
  end
  msgs = Message.where(user_id: [e["teacher_id"], e["student_id"]]).where("created_at > ?", since)
                .pluck(:user_id, :notification_name, :path_type, :subject, :workflow_state, :context_id)
                .map { |u, nn, pt, sub, ws, cid| [names[u], nn, pt, scrub.call(sub), ws, names[cid]] }.sort
  dm = DelayedMessage.where(communication_channel_id: CommunicationChannel.where(user_id: e["student_id"])).where("created_at > ?", since).count
  jobs = Delayed::Job.where("created_at > ?", since).map { |j| scrub.call(j.handler) }.select { |h| KEYS.any? { |k| h.include?(k) } }.sort
  { topics:, items:, msgs:, dm:, jobs:, course_touched: Course.find(e["course_id"]).updated_at > since }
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
# leave the slot's DB without the notification the "ann" phase made
Notification.where(name: "New Announcement").find_each do |n|
  NotificationPolicy.where(notification_id: n.id).delete_all
  n.delete
end
puts "DB SUMMARY: #{bad} diffs"
exit(bad.zero? ? 0 : 1)
