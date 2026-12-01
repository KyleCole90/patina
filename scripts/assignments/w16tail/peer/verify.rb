# frozen_string_literal: true

# Peer review assignment is random (wave 16 rule 3): compare the invariants both
# Rails runs share, and every non-random column.
require "json"
setup = JSON.parse(ENV.fetch("FIXTURES"))

def state(e)
  since = Time.zone.parse(e["since"])
  course = Course.find(e["course_id"])
  names = {}
  e.each { |k, v| names[v] = k if v.is_a?(Integer) }
  asgs = course.assignments.order(:title).to_a
  asgs.each { |a| names[a.id] = "a_#{a.title}" }
  out = {}
  asgs.each do |a|
    subs = a.submissions.order(:user_id).to_a
    reqs = AssessmentRequest.where(asset_id: subs.map(&:id)).to_a
    out["#{names[a.id]} row"] = a.attributes.slice("peer_review_count", "peer_reviews_assigned", "workflow_state").merge("recent" => a.updated_at >= since)
    out["#{names[a.id]} counts"] = {
      requests: reqs.size,
      per_reviewer: reqs.group_by(&:assessor_id).transform_values(&:size).values.sort,
      per_reviewee: reqs.group_by(&:user_id).transform_values(&:size).values.sort,
      self_reviews: reqs.count { |r| r.user_id == r.assessor_id },
      duplicates: reqs.size - reqs.map { |r| [r.user_id, r.assessor_id] }.uniq.size,
      columns: reqs.map { |r| [r.workflow_state, r.asset_type, r.assessor_asset_type, r.rubric_association_id, r.peer_review_sub_assignment_id, r.uuid.to_s.size, Submission.find(r.assessor_asset_id).user_id == r.assessor_id, Submission.find(r.asset_id).user_id == r.user_id] }.uniq,
      reviewer_subs_touched: reqs.map { |r| Submission.find(r.assessor_asset_id).updated_at >= since }.uniq,
    }
    streams = StreamItem.where(asset_type: "AssessmentRequest", asset_id: reqs.map(&:id)).to_a
    out["#{names[a.id]} streams"] = streams.map do |s|
      r = reqs.find { |x| x.id == s.asset_id }
      data = YAML.unsafe_load(StreamItem.connection.select_value("SELECT data FROM public.stream_items WHERE id = #{s.id}"))
      data = data.except("id", "created_at", "updated_at", "user_id", "asset_id", "assessor_asset_id", "assessor_id", "uuid")
      [s.context_type, s.stream_item_instances.map { |i| [i.user_id == r.assessor_id, i.workflow_state, i.hidden] }, data.sort_by { |k, _| k.to_s }.to_h.inspect.gsub(/\b\d{4,}\b/, "N")]
    end.sort_by(&:inspect)
  end
  out["versions"] = Version.where(versionable_type: "Assignment", versionable_id: asgs.map(&:id)).order(:versionable_id, :number)
                           .map { |v| [names[v.versionable_id], v.number, v.yaml.lines.reject { |l| l.match?(/_at:|lti_context_id|^id:|context_id|root_account_id|assignment_group_id|^  (utc|time|zone)/) }.sort] }
  out["jobs"] = Delayed::Job.where("created_at >= ?", since).order(:id).map(&:tag).sort
  out
end

r = state(setup["rails"])
u = state(setup["rust"])
bad = 0
r.each_key do |k|
  if r[k] == u[k]
    puts "DB OK   #{k}"
  else
    bad += 1
    puts "DB DIFF #{k}\n  rails: #{r[k].inspect[0, 1500]}\n  rust : #{u[k].inspect[0, 1500]}"
  end
end
puts "DB SUMMARY: #{bad} diffs"
puts "STATE_OK" if bad.zero?
