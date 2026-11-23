# Records Ruby's JSON output for assignment, submission, assignment_group,
# locked_for and avatar serializers to $OUT/<kind>.jsonl.
require "json"
require "active_support/testing/time_helpers"
extend ActiveSupport::Testing::TimeHelpers

OUT_DIR = ENV.fetch("OUT")
R = Random.new(Integer(ENV.fetch("SERIALIZER_SEED", "4242")) + 23)
ORIGIN = "http://www.example.com"
Account.current_domain_root_account = Account.default

def host_for(controller_class, string_ids)
  accept = string_ids ? "application/json+canvas-string-ids" : "application/json"
  env = Rack::MockRequest.env_for("#{ORIGIN}/api/v1/x", "HTTP_ACCEPT" => accept)
  host = controller_class.new
  host.set_request!(ActionDispatch::Request.new(env))
  host.set_response!(ActionDispatch::Response.new)
  host.instance_variable_set(:@domain_root_account, Account.default)
  host.params[:include] = []
  host
end

class Case
  include ActiveSupport::Testing::TimeHelpers

  def initialize(kind, controller_class, out)
    @kind = kind
    @out = out
    @controller_class = controller_class
  end

  def emit(viewer_id, args, string_ids: nil)
    string_ids = (R.rand < 0.35) if string_ids.nil?
    AdheresToPolicy::Cache.clear
    RequestCache.clear
    viewer = viewer_id && User.find(viewer_id)
    host = host_for(@controller_class, string_ids)
    host.instance_variable_set(:@current_user, viewer)
    frozen_t = Time.now.utc.change(usec: 0)
    now = frozen_t.iso8601
    value = nil
    travel_to(frozen_t) { value = yield(host, viewer) }
    json = ActiveSupport::JSON.encode(host.send(:json_cast, value))
    @out.puts({ kind: @kind, viewer: viewer_id, string_ids:, now:, args:, json: }.to_json)
  rescue => e
    warn "#{@kind} #{args.inspect}: #{e.class}: #{e.message}\n  #{e.backtrace.first(4).join("\n  ")}"
  end
end

def kind(name, controller_class = AssignmentsApiController)
  File.open(File.join(OUT_DIR, "#{name}.jsonl"), "w") do |out|
    c = Case.new(name, controller_class, out)
    yield c
  end
  puts "#{name}: recorded"
end

def viewers_for(course)
  students = course.enrollments.where(type: "StudentEnrollment", workflow_state: "active").pluck(:user_id).uniq.first(2)
  teachers = course.enrollments.where(type: "TeacherEnrollment", workflow_state: "active").pluck(:user_id).uniq.first(1)
  observers = course.enrollments.where(type: "ObserverEnrollment", workflow_state: "active").pluck(:user_id).uniq.first(1)
  admins = AccountUser.where(account_id: course.account.account_chain_ids).pluck(:user_id).uniq.first(1)
  (students + teachers + observers + admins + [nil]).uniq
end

world = JSON.parse(File.read(File.join(File.dirname(OUT_DIR), "world.json")))
courses = Course.where(id: world["courses"]).order(:id).to_a

# 1. Assignment cases
ASSIGNMENT_OPT_SHAPES = [
  { include_discussion_topic: false, override_dates: true },
  { include_discussion_topic: false, override_dates: false, include_all_dates: true, include_can_edit: true, include_module_ids: true },
  { include_discussion_topic: false, override_dates: true, include_overrides: true, include_grades_published: true, include_has_rubric: true, include_visibility: true },
  { include_discussion_topic: false, override_dates: true, needs_grading_count_by_section: true, include_can_submit: true, include_ab_guid: true, include_peer_review: true },
  { include_discussion_topic: false, override_dates: false, exclude_response_fields: %w[description rubric needs_grading_count in_closed_grading_period] },
  { include_discussion_topic: true, override_dates: true, include_checkpoints: true }
].freeze

kind("assignment", AssignmentsApiController) do |c|
  courses.each do |course|
    viewers = viewers_for(course)
    asgs = Assignment.where(id: world["assignments"], context_id: course.id).order(:id).to_a
    asgs.each_with_index do |asg, idx|
      viewers.each_with_index do |vid, vidx|
        shape = ASSIGNMENT_OPT_SHAPES[(idx + vidx) % ASSIGNMENT_OPT_SHAPES.size].dup
        sub_id = nil
        if (idx + vidx) % 3 == 0 && vid
          sub_id = asg.submissions.find_by(user_id: vid)&.id
        end
        args = shape.merge(
          assignment: asg.id,
          submission_id: sub_id,
          include_score_statistics: sub_id.present?
        )
        c.emit(vid, args) do |host, viewer|
          host.instance_variable_set(:@context, course)
          a = Assignment.find(asg.id)
          opts = shape.dup
          if sub_id
            opts[:submission] = Submission.find(sub_id)
            opts[:include_score_statistics] = true
          end
          host.send(:assignment_json, a, viewer, nil, opts)
        end
      end
    end
  end
end

# 2. Submission cases
SUBMISSION_SHAPES = [
  { includes: [] },
  { includes: %w[html_url group visibility submission_status grading_status student_entered_score] },
  { includes: %w[user], anonymize_user_id: false },
  { includes: %w[user_summary], anonymize_user_id: true },
  { includes: %w[assignment] },
  { includes: [], exclude_response_fields: %w[preview_url body] },
  { includes: %w[submission_comments] } # triggers Unported cleanly
].freeze

kind("submission", SubmissionsApiController) do |c|
  subs = Submission.where(id: world["submissions"]).order(:id).to_a
  subs.each_with_index do |sub, idx|
    course = sub.assignment.context
    viewers = viewers_for(course).compact
    viewers.each_with_index do |vid, vidx|
      shape = SUBMISSION_SHAPES[(idx + vidx) % SUBMISSION_SHAPES.size]
      args = shape.merge(submission: sub.id, assignment: sub.assignment_id)
      c.emit(vid, args) do |host, viewer|
        host.instance_variable_set(:@context, course)
        s = Submission.find(sub.id)
        a = Assignment.find(sub.assignment_id)
        params = {}
        params[:include] = shape[:includes] if shape[:includes]&.any?
        params[:exclude_response_fields] = shape[:exclude_response_fields] if shape[:exclude_response_fields]
        params[:anonymize_user_id] = true if shape[:anonymize_user_id]
        host.send(:submission_json, s, a, viewer, nil, course, shape[:includes] || [], params)
      end
    end
  end
end

# 3. AssignmentGroup cases
AG_SHAPES = [
  { includes: [], override_assignment_dates: true, exclude_response_fields: [] },
  { includes: %w[assignments], override_assignment_dates: true, exclude_response_fields: [] },
  {
    includes: %w[assignments grades_published has_rubric assignment_visibility module_ids checkpoints peer_review],
    override_assignment_dates: false,
    exclude_response_fields: %w[description rubric needs_grading_count in_closed_grading_period]
  },
  {
    includes: %w[assignments all_dates can_edit overrides],
    override_assignment_dates: false,
    exclude_response_fields: %w[description rubric]
  },
  {
    includes: %w[assignments submission score_statistics],
    override_assignment_dates: true,
    exclude_response_fields: []
  }
].freeze

kind("assignment_group", AssignmentGroupsController) do |c|
  courses.each do |course|
    viewers = viewers_for(course)
    groups = AssignmentGroup.where(id: world["assignment_groups"], context_id: course.id).order(:position, :id).to_a
    groups.each_with_index do |grp, gidx|
      viewers.each_with_index do |vid, vidx|
        shape = AG_SHAPES[(gidx + vidx) % AG_SHAPES.size]
        # Pre-compute the assignment ids for this group (excluding discussion_topic when discussion_topic not included)
        asgs = AssignmentGroup.visible_assignments(vid && User.find(vid), course, [grp]).order(:position, :due_at, :title).to_a
        subs_map = {}
        if shape[:includes].include?("submission") && vid
          course.submissions.where(assignment_id: asgs.map(&:id), user_id: vid).each do |s|
            subs_map[s.assignment_id] = s.id
          end
        end
        args = shape.merge(
          group: grp.id,
          assignments: asgs.map(&:id),
          submissions: subs_map.transform_keys(&:to_s)
        )
        c.emit(vid, args) do |host, viewer|
          host.instance_variable_set(:@context, course)
          g = AssignmentGroup.find(grp.id)
          a_objs = asgs.map { |x| Assignment.find(x.id) }
          s_objs = subs_map.transform_values { |sid| Submission.find(sid) }
          opts = {
            stringify_json_ids: host.send(:stringify_json_ids?),
            override_assignment_dates: shape[:override_assignment_dates],
            exclude_response_fields: shape[:exclude_response_fields],
            assignments: a_objs,
            include_overrides: shape[:includes].include?("overrides"),
            include_score_statistics: shape[:includes].include?("score_statistics"),
            submissions: s_objs
          }
          host.send(:assignment_group_json, g, viewer, nil, shape[:includes], opts)
        end
      end
    end
  end
end

# 4. LockedFor cases
kind("locked_for", AssignmentsApiController) do |c|
  courses.each do |course|
    viewers = viewers_for(course)
    asgs = Assignment.where(id: world["assignments"], context_id: course.id).order(:id).to_a
    asgs.each do |asg|
      viewers.each do |vid|
        c.emit(vid, { assignment: asg.id }) do |host, viewer|
          host.instance_variable_set(:@context, course)
          a = Assignment.find(asg.id)
          h = {}
          host.send(:locked_json, h, a, viewer, "assignment")
          h
        end
      end
    end
  end
end

# 5. Avatar cases
kind("avatar", UsersController) do |c|
  User.where(id: world["users"]).where.not(workflow_state: "deleted").order(:id).limit(16).each_with_index do |u, idx|
    api_req = idx.even?
    c.emit(u.id, { user: u.id, api_request: api_req }) do |host, _viewer|
      host.define_singleton_method(:api_request?) { api_req }
      host.send(:avatars_json_for_user, User.find(u.id))
    end
  end
end
