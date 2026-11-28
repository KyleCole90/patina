# frozen_string_literal: true
require "json"
setup = JSON.parse(File.read(ARGV[0]))

def state(e)
  since = Time.zone.parse(e["since"])
  names = { e["s1_id"] => "s1", e["s2_id"] => "s2", e["teacher_id"] => "teacher", e["course_id"] => "course" }
  %w[plain_id ck_id rtt_id rte_id].each { |k| names[e[k]] = k }
  asg_ids = %w[plain_id ck_id rtt_id rte_id].map { |k| e[k] }
  subs = Submission.where(assignment_id: asg_ids).order(:assignment_id, :user_id).to_a
  names.merge!(subs.to_h { |s| [s.id, "sub_#{names[s.assignment_id]}_#{names[s.user_id]}"] })
  norm = ->(str) { str.to_s.gsub(/^(anonymous_id|lti_id|lti_user_id): \S+$/, "\\1: X").gsub(/\b(teacher|s1|s2) [ru]\b/, "\\1 X").gsub(/\d{4}-\d\d-\d\d[ T][\d:.]+( ?Z|UTC)?/, "T").gsub(/\b\d+\b/) { |d| names[d.to_i] || "N" } }
  rows = subs.sort_by { |s| names[s.id] }.map do |s|
    [names[s.id], s.workflow_state, s.grade, s.score, s.published_grade, s.published_score, s.grader_id && names[s.grader_id],
     s.graded_at.nil?, s.graded_anonymously, s.grade_matches_current_submission, s.posted_at.nil?, s.excused, s.points_deducted,
     s.updated_at > since]
  end
  versions = Version.where(versionable_type: "Submission", versionable_id: subs.map(&:id)).order(:versionable_id, :number)
                    .map { |v| [names[v.versionable_id], v.number, norm.call(v.yaml)] }.sort_by(&:inspect)
  cps = ContentParticipation.where(content_type: "Submission", content_id: subs.map(&:id)).order(:content_id)
                            .map { |c| [names[c.content_id], names[c.user_id], c.workflow_state, c.content_item] }.sort_by(&:inspect)
  cpc = ContentParticipationCount.where(context_type: "Course", context_id: e["course_id"]).order(:user_id)
                                 .map { |c| [names[c.user_id], c.content_type, c.unread_count] }
  scores = Score.joins(:enrollment).where(enrollments: { course_id: e["course_id"] }).order("enrollments.user_id", :assignment_group_id, :course_score)
                .map { |s| [names[s.enrollment.user_id], s.course_score, s.assignment_group_id.nil?, s.current_score, s.final_score, s.unposted_current_score] }
  audits = Auditors::ActiveRecord::GradeChangeRecord.where(context_id: e["course_id"]).order(:id)
                                                    .map { |a| [names[a.submission_id], a.grade_after, a.score_after, a.grade_before, a.score_before, a.grader_id && names[a.grader_id], a.version_number] } rescue ["n/a"]
  jobs = Delayed::Job.where("created_at >= ?", since).order(:id).map { |j| [j.tag, j.strand && norm.call(j.strand), j.singleton && norm.call(j.singleton)] }
                     .select { |j| j.inspect.match?(/course|sub_|plain|ck|rtt|rte|s1|s2|Submission|Score|Grade/) }.sort_by(&:inspect)
  { rows:, versions:, cps:, cpc:, scores:, audits:, jobs: }
end

r = state(setup["rails"])
u = state(setup["rust"])
bad = 0
r.each_key do |k|
  if r[k] == u[k]
    puts "DB OK   #{k} (#{r[k].size})"
  else
    bad += 1
    puts "DB DIFF #{k}\n  rails: #{r[k].inspect}\n  rust : #{u[k].inspect}"
  end
end
puts "DB SUMMARY: #{bad} diffs"
exit(bad.zero? ? 0 : 1)
