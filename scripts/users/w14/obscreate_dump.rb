# frozen_string_literal: true
require_relative "_changes"
t0 = Time.at(Setting.get("w14_marker", "0").to_f).utc
rel = ->(t) { t && t > t0 ? "changed" : "setup" }
eid0 = Enrollment.minimum(:id)
puts({
  changes: W14Changes.report,
  enrollments: Enrollment.order(:id).map { |e| [e.user.name, e.course.name, e.type, e.workflow_state, e.associated_user&.name, e.role.name, e.course_section_id == e.course.default_section.id, e.root_account_id == Account.default.id, e.uuid.present?, e.start_at, e.end_at, rel.(e.updated_at)] },
  states: EnrollmentState.order(:enrollment_id).map { |s| [s.enrollment_id - eid0, s.state, s.restricted_access, s.state_is_current, s.access_is_current, s.state_started_at.nil?, s.state_valid_until.nil?, rel.(s.updated_at), s.lock_version] },
  links: UserObservationLink.order(:id).map { |l| [l.student.name, l.workflow_state] },
  users: User.order(:id).map { |u| [u.name, rel.(u.updated_at)] },
  courses: Course.order(:id).map { |c| [c.name, rel.(c.updated_at)] },
  uaa: UserAccountAssociation.order(:user_id, :account_id).map { |a| [a.user.name, a.account.name, a.depth, rel.(a.updated_at)] },
  jobs: Delayed::Job.order(:id).map { |j| [j.tag, j.strand&.gsub(/\d+/, "N"), j.singleton&.gsub(/\d+/, "N")] },
}.to_json)
