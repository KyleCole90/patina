# frozen_string_literal: true
require "json"
setup = JSON.parse(File.read(ARGV[0]))

def state(e)
  since = Time.zone.parse(e["since"])
  names = { e["teacher_id"] => "teacher", e["s1_id"] => "s1", e["course_id"] => "course", e["g1_id"] => "g1",
            e["r1_id"] => "r1", e["ra1_id"] => "ra1", e["u1_id"] => "u1", e["u2_id"] => "u2", e["u3_id"] => "u3", e["u4_id"] => "u4", e["u5_id"] => "u5", e["att_id"] => "att", e["att2_id"] => "att2", e["attc_id"] => "attc", e["u6_id"] => "u6", e["u7_id"] => "u7", e["u8_id"] => "u8", e["u9_id"] => "u9", e["u6_old_id"] => "u6old", e["u7_old_id"] => "u7old", e["u8_old_id"] => "u8old", e["u9_old_id"] => "u9old" }
  tids = [e["r1_id"], e["u1_id"], e["u2_id"], e["u3_id"], e["u4_id"], e["u5_id"], e["u6_id"], e["u7_id"], e["u8_id"], e["u9_id"]]
  ovs = AssignmentOverride.where(discussion_topic_id: tids).or(AssignmentOverride.where(assignment_id: e["ra1_id"])).order(:id).to_a
  ovs.each_with_index { |o, i| names[o.id] = "ov#{i}" }
  norm = lambda do |str|
    str.to_s.gsub(/^(lti_context_id|anonymous_id|lti_id): \S+$/, "\\1: X")
       .gsub(/\b(teacher|s1|UE) [ru]\b/, "\\1 X")
       .gsub(/(course|assignment|discussion_topic|user)_(\d+)/) { "#{$1}_#{names[$2.to_i] || "N"}" }
       .gsub(/\d{4}-\d\d-\d\d[ T][\d:.]+( ?Z|UTC)?/, "T").gsub(/\b\d+\b/) { |d| names[d.to_i] || "N" }
  end
  canon = lambda do |v|
    case v
    when Hash then v.transform_keys(&:to_s).except("context_code").transform_values { |x| canon.call(x) }.sort.to_h
    when Array then v.map { |x| canon.call(x) }
    when Time, DateTime, ActiveSupport::TimeWithZone then "<TS>"
    when Integer then names[v] || (v > 99 ? "N" : v)
    when String then norm.call(v)
    else v
    end
  end
  tsx = ->(h) { h.transform_values { |x| x.is_a?(Time) ? x.utc.iso8601 : x } }
  a = Assignment.find(e["ra1_id"])
  tskip = %w[id created_at updated_at context_id assignment_id old_assignment_id user_id editor_id root_account_id last_reply_at edited_at posted_at context_code attachment_id]
  {
    asg: [tsx.call(a.attributes.except(*%w[id created_at updated_at lti_context_id context_id assignment_group_id root_account_id])), a.updated_at > since],
    versions: Version.where(versionable_type: "Assignment", versionable_id: a.id).order(:number).map { |v| [v.number, norm.call(v.yaml)] },
    topics: DiscussionTopic.where(id: tids).order(:id).map { |t| [names[t.id], names[t.attachment_id], names[t.assignment_id], names[t.old_assignment_id], tsx.call(t.attributes.except(*tskip)), names[t.editor_id], t.updated_at > since] },
    ovs: ovs.map { |o| [names[o.id], names[o.assignment_id], names[o.discussion_topic_id], o.set_type, o.workflow_state, o.lock_at&.utc&.iso8601, o.lock_at_overridden, o.unlock_at_overridden, o.title&.gsub(/ [ru]\b/, " X"), o.assignment_version, o.assignment_override_students.map { |x| [names[x.user_id], x.workflow_state] }] },
    ovv: Version.where(versionable_type: "AssignmentOverride", versionable_id: ovs.map(&:id)).order(:versionable_id, :number).map { |v| [names[v.versionable_id], v.number, norm.call(v.yaml)] },
    subs: Submission.where(assignment_id: a.id).order(:user_id).map { |x| [names[x.user_id], x.workflow_state, x.updated_at > since] },
    progresses: Progress.where(context_type: "Course", context_id: e["course_id"]).where("created_at >= ?", since).order(:id).map { |p| [p.tag, p.workflow_state] },
    sis: StreamItem.where(asset_type: "DiscussionTopic", asset_id: tids).order(:asset_id).map { |si| [names[si.asset_id], canon.call(YAML.unsafe_load(si.read_attribute_before_type_cast("data"))), si.stream_item_instances.order(:user_id).map { |i| [names[i.user_id], i.workflow_state] }] },
    scores: Score.joins(:enrollment).where(enrollments: { course_id: e["course_id"] }).order("enrollments.user_id", :assignment_group_id, :course_score)
                 .map { |sc| [names[sc.enrollment.user_id], sc.course_score, names[sc.assignment_group_id], sc.current_score, sc.final_score, sc.workflow_state] },
    att: Attachment.where(id: e["att_id"]).map { |x| [x.locked, x.updated_at > since] },
    groups: AssignmentGroup.where(id: e["g1_id"]).map { |g| g.updated_at > since },
    jobs: Delayed::Job.where("created_at >= ?", since).order(:id).map { |j| [j.tag, j.strand && norm.call(j.strand)] }
                      .select { |j| j.inspect.match?(/course|ra1|r1|u\d|s1|teacher/) }.sort_by(&:inspect)
  }
end

r = state(setup["rails"])
u = state(setup["rust"])
bad = 0
r.each_key do |k|
  if r[k] == u[k]
    puts "DB OK   #{k} (#{r[k].size})"
  else
    bad += 1
    Array(r[k]).zip(Array(u[k])).each_with_index do |(a, b), i|
      next if a == b
      if a.is_a?(Array) && a.last.is_a?(String) && a.last.start_with?("---") && b.is_a?(Array)
        puts "DB DIFF #{k}[#{i}] #{a.first(a.size - 1).inspect}"
        a.last.lines.zip(b.last.to_s.lines).each_with_index { |(x, y), j| puts "   L#{j}: R=#{x.inspect} U=#{y.inspect}" if x != y }
      else
        puts "DB DIFF #{k}[#{i}]\n  rails: #{a.inspect}\n  rust : #{b.inspect}"
      end
    end
    puts "DB DIFF #{k} sizes #{Array(r[k]).size} vs #{Array(u[k]).size}" if Array(r[k]).size != Array(u[k]).size
  end
end
puts "DB SUMMARY: #{bad} diffs"
exit(bad.zero? ? 0 : 1)
