# Records Rails JSON for extended submission serializers to $OUT/cases.jsonl.
require "json"
require "active_support/testing/time_helpers"
extend ActiveSupport::Testing::TimeHelpers

OUT_DIR = ENV.fetch("OUT")
ORIGIN = "http://www.example.com"
Account.current_domain_root_account = Account.default

world = JSON.parse(File.read(File.join(File.dirname(OUT_DIR), "world.json")))
course = Course.find(world["course"])
viewers = world["users"].values.uniq

def host_for(controller_class, string_ids, course, viewer)
  accept = string_ids ? "application/json+canvas-string-ids" : "application/json"
  env = Rack::MockRequest.env_for("#{ORIGIN}/api/v1/x", "HTTP_ACCEPT" => accept)
  host = controller_class.new
  host.set_request!(ActionDispatch::Request.new(env))
  host.set_response!(ActionDispatch::Response.new)
  host.instance_variable_set(:@domain_root_account, Account.default)
  host.instance_variable_set(:@context, course)
  host.instance_variable_set(:@current_user, viewer)
  host.params[:include] = []
  host
end

File.open(File.join(OUT_DIR, "cases.jsonl"), "w") do |out|
  emit = lambda do |kind, controller_class, viewer_id, string_ids, args, &blk|
    AdheresToPolicy::Cache.clear
    RequestCache.clear
    viewer = viewer_id && User.find(viewer_id)
    host = host_for(controller_class, string_ids, course, viewer)
    frozen_t = Time.now.utc.change(usec: 0)
    now = frozen_t.iso8601
    val = nil
    travel_to(frozen_t) { val = blk.call(host, viewer) }
    json = ActiveSupport::JSON.encode(host.send(:json_cast, val))
    out.puts({ kind:, viewer: viewer_id, string_ids:, now:, args:, json: }.to_json)
  end

  # 1. full_submission_json cases
  include_sets = [
    %w[submission_comments],
    %w[submission_html_comments],
    %w[submission_comments has_postable_comments],
    %w[rubric_assessment],
    %w[full_rubric_assessment],
    %w[submission_history],
    %w[submission_comments rubric_assessment user assignment],
    %w[submission_comments visibility submission_status grading_status],
    %w[read_state]
  ]

  Submission.where(id: world["submissions"]).order(:id).each do |sub|
    asg = sub.assignment
    include_sets.each_with_index do |incs, idx|
      viewers.each do |vid|
        # For read_state, avoid mutating state across cases by resetting participations before each read_state case
        ContentParticipation.where(content: sub).delete_all if incs.include?("read_state")
        string_ids = ((idx + vid) % 3 == 0)
        emit.call("submission", SubmissionsApiController, vid, string_ids, {
          submission: sub.id,
          assignment: asg.id,
          includes: incs
        }) do |host, viewer|
          s = Submission.find(sub.id)
          Submission.bulk_load_attachments_and_previews([s])
          host.params[:include] = incs
          host.send(:submission_json, s, asg, viewer, {}, course, incs, host.params)
        end
        ContentParticipation.where(content: sub).delete_all if incs.include?("read_state")
      end
    end
  end

  # 2. assessment_request_json cases
  ar_include_sets = [[], %w[user], %w[submission_comments], %w[user submission_comments]]
  AssessmentRequest.where(id: world["assessment_requests"]).order(:id).each do |ar|
    ar_include_sets.each_with_index do |incs, idx|
      viewers.each do |vid|
        string_ids = ((idx + vid) % 2 == 0)
        emit.call("assessment_request", PeerReviewsApiController, vid, string_ids, {
          assessment_request: ar.id,
          submission: ar.asset_id,
          assignment: ar.asset.assignment_id,
          includes: incs
        }) do |host, viewer|
          host.send(:assessment_request_json, ar, viewer, {}, Set.new(incs))
        end
      end
    end
  end

  # 3. anonymous_user_display_json cases
  a2 = Assignment.find(world["assignments"][1])
  a2.submissions.order(:id).each do |sub|
    emit.call("anonymous_user_display", SubmissionsApiController, viewers.first, false, {
      submission: sub.id,
      assignment: a2.id,
      user: sub.user_id
    }) do |host, _viewer|
      host.send(:anonymous_user_display_json, sub, a2)
    end
  end
end

puts "recorded submissions serializer cases"
