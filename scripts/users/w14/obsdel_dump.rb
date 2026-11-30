# frozen_string_literal: true
t0 = Time.at(Setting.get("w14_marker", "0").to_f).utc
rel = ->(t) { t && t > t0 ? "changed" : "setup" }
puts({
  enrollments: Enrollment.order(:id).map { |e| [e.user.name, e.course.name, e.type, e.workflow_state, e.associated_user&.name, rel.(e.updated_at)] },
  states: EnrollmentState.joins(:enrollment).order(:enrollment_id).map { |s| [s.enrollment_id - Enrollment.minimum(:id), s.state, s.restricted_access, s.state_is_current, s.access_is_current, s.state_started_at.nil?, s.state_valid_until.nil?, rel.(s.updated_at), s.lock_version] },
  scores: Score.order(:id).map { |s| [s.enrollment_id - Enrollment.minimum(:id), s.workflow_state, rel.(s.updated_at)] },
  links: UserObservationLink.order(:id).map { |l| [l.student.name, l.workflow_state, rel.(l.updated_at)] },
  users: User.order(:id).map { |u| [u.name, rel.(u.updated_at)] },
  courses: Course.order(:id).map { |c| [c.name, rel.(c.updated_at)] },
  uaa: UserAccountAssociation.order(:user_id, :account_id).map { |a| [a.user.name, a.account.name, a.depth, rel.(a.updated_at)] },
  jobs: Delayed::Job.order(:id).map { |j| [j.tag, j.strand, j.singleton&.gsub(/\d+/, "N")] },
  favorites: Favorite.count, overrides: AssignmentOverrideStudent.count,
}.to_json)
