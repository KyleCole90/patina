# frozen_string_literal: true
require "json"
setup = JSON.parse(File.read(ARGV[0]))

def state(e)
  since = Time.zone.parse(e["since"])
  names = { e["teacher_id"] => "teacher", e["s1_id"] => "s1", e["course_id"] => "course", e["g1_id"] => "g1", e["g2_id"] => "g2" }
  (1..9).each { |i| names[e["t#{i}_id"]] = "t#{i}"; names[e["a#{i}_id"]] = "a#{i}" }
  norm = lambda do |str|
    str.to_s.gsub(/^(lti_context_id|anonymous_id|lti_id): \S+$/, "\\1: X")
       .gsub(/\b(teacher|s1|GT) [ru]\b/, "\\1 X")
       .gsub(/(course|assignment|discussion_topic|user)_(\d+)/) { "#{$1}_#{names[$2.to_i] || "N"}" }
       .gsub(/\d{4}-\d\d-\d\d[ T][\d:.]+( ?Z|UTC)?/, "T").gsub(/\b\d+\b/) { |d| names[d.to_i] || "N" }
  end
  ids = (1..9).map { |i| e["a#{i}_id"] }
  tids = (1..9).map { |i| e["t#{i}_id"] }
  skip = %w[id created_at updated_at lti_context_id context_id assignment_group_id root_account_id]
  asgs = Assignment.where(id: ids).order(:id).map do |a|
    [names[a.id], a.attributes.except(*skip).transform_values { |x| x.is_a?(Time) ? x.utc.iso8601 : x }, names[a.assignment_group_id], a.updated_at > since]
  end
  versions = Version.where(versionable_type: "Assignment", versionable_id: ids).order(:versionable_id, :number)
                    .map { |v| [names[v.versionable_id], v.number, norm.call(v.yaml)] }
  tskip = %w[id created_at updated_at context_id assignment_id user_id editor_id root_account_id last_reply_at edited_at posted_at context_code old_assignment_id]
  topics = DiscussionTopic.where(id: tids).order(:id).map do |t|
    [names[t.id], names[t.old_assignment_id], t.attributes.except(*tskip).transform_values { |x| x.is_a?(Time) ? x.utc.iso8601 : x }, names[t.editor_id], t.updated_at > since,
     t.edited_at.nil? || t.edited_at > since, t.last_reply_at.nil? || t.last_reply_at > since]
  end
  ovs = AssignmentOverride.where(assignment_id: ids).order(:id).map do |o|
    [names[o.assignment_id], o.set_type, o.workflow_state, o.due_at&.utc&.iso8601, o.due_at_overridden, o.lock_at_overridden, o.unlock_at_overridden,
     o.all_day, o.title&.gsub(/ [ru]\b/, " X"), o.assignment_version, o.assignment_override_students.map { |s| names[s.user_id] }]
  end
  ovv = Version.where(versionable_type: "AssignmentOverride", versionable_id: AssignmentOverride.where(assignment_id: ids).select(:id)).order(:id).map { |v| norm.call(v.yaml) }
  subs = Submission.where(assignment_id: ids).order(:assignment_id, :user_id)
                   .map { |s| [names[s.assignment_id], names[s.user_id], s.workflow_state, s.cached_due_date&.utc&.iso8601, s.updated_at > since] }
  groups = AssignmentGroup.where(id: [e["g1_id"], e["g2_id"]]).order(:id).map { |g| [names[g.id], g.updated_at > since] }
  scrub = ->(x) { norm.call(x) }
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
  sis = StreamItem.where(asset_type: "DiscussionTopic", asset_id: tids).order(:asset_id).map do |si|
    [names[si.asset_id], canon.call(YAML.unsafe_load(si.read_attribute_before_type_cast("data"))), si.updated_at > since, si.stream_item_instances.order(:user_id).map { |i| [names[i.user_id], i.workflow_state] }]
  end
  tags = ContentTag.where(content_type: "Assignment", content_id: ids).or(ContentTag.where(content_type: "DiscussionTopic", content_id: tids))
                   .order(:content_type, :id).map { |t| [t.content_type, names[t.content_id], t.title&.sub(/ [ru]$/, ""), t.workflow_state, t.updated_at > since] }
  mods = ContextModule.where(context_id: e["course_id"], context_type: "Course").order(:id).map { |m| [m.workflow_state, m.updated_at > since] }
  scores = Score.joins(:enrollment).where(enrollments: { course_id: e["course_id"] }).order("enrollments.user_id", :assignment_group_id, :course_score)
                .map { |sc| [names[sc.enrollment.user_id], sc.course_score, names[sc.assignment_group_id], sc.current_score, sc.final_score, sc.unposted_current_score, sc.workflow_state] }
  cmp = ContextModuleProgression.joins(:context_module).where(context_modules: { context_id: e["course_id"] }).count
  jobs = Delayed::Job.where("created_at >= ?", since).order(:id).map { |j| [j.tag, j.strand && norm.call(j.strand), j.singleton && norm.call(j.singleton)] }
                     .select { |j| j.inspect.match?(/course|a\d|t\d|s1|teacher/) }.sort_by(&:inspect)
  { asgs:, versions:, topics:, ovs:, ovv:, subs:, groups:, sis:, tags:, mods:, scores:, cmp:, jobs: }
end

r = state(setup["rails"])
u = state(setup["rust"])
bad = 0
r.each_key do |k|
  if r[k] == u[k]
    puts "DB OK   #{k} (#{r[k].is_a?(Array) ? r[k].size : r[k]})"
  else
    bad += 1
    if r[k].is_a?(Array) && u[k].is_a?(Array)
      r[k].zip(u[k]).each_with_index do |(a, b), i|
        next if a == b
        if a.is_a?(Array) && a.size == 3 && a[2].is_a?(String)
          al = a[2].lines; bl = b.to_a[2].to_s.lines
          puts "DB DIFF #{k}[#{i}] #{a[0]} v#{a[1]} vs #{b&.first(2).inspect}"
          al.zip(bl).each_with_index { |(x, y), j| puts "   L#{j}: R=#{x.inspect} U=#{y.inspect}" if x != y }
          puts "   len #{al.size} vs #{bl.size}" if al.size != bl.size
        else
          puts "DB DIFF #{k}[#{i}]\n  rails: #{a.inspect}\n  rust : #{b.inspect}"
        end
      end
      puts "DB DIFF #{k} sizes #{r[k].size} vs #{u[k].size}" if r[k].size != u[k].size
    else
      puts "DB DIFF #{k}\n  rails: #{r[k].inspect}\n  rust : #{u[k].inspect}"
    end
  end
end
puts "DB SUMMARY: #{bad} diffs"
exit(bad.zero? ? 0 : 1)
