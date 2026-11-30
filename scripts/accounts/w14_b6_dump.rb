# frozen_string_literal: true
require "json"
n = ->(uid) { User.find_by(id: uid)&.name }
puts({
  enrollments: Enrollment.order(:id).map { |e| [n.(e.user_id), e.workflow_state] },
  enrollment_states: EnrollmentState.order(:enrollment_id).pluck(:state, :lock_version),
  scores: Score.order(:id).pluck(:workflow_state),
  pseudonyms: Pseudonym.order(:id).map { |p| [p.unique_id, p.workflow_state, !p.deleted_at.nil?] },
  ccs: CommunicationChannel.order(:id).map { |c| [c.path, c.workflow_state] },
  account_users: AccountUser.order(:id).map { |a| [n.(a.user_id), a.workflow_state] },
  uaa: UserAccountAssociation.order(:user_id, :account_id).map { |u| [n.(u.user_id), u.account.name, u.depth] },
  memberships: GroupMembership.order(:id).pluck(:workflow_state),
  users: User.order(:id).map { |u| [u.name, u.workflow_state, u.root_account_ids] },
  pseudonym_audits: Auditors::ActiveRecord::PseudonymRecord.order(:id).map { |r| [Pseudonym.find(r.pseudonym_id).unique_id, r.action, r.performing_user_id] },
  account_user_audits: Auditors::ActiveRecord::AccountUserRecord.order(:id).map { |r| [n.(AccountUser.find(r.account_user_id).user_id), r.action, n.(r.performing_user_id)] },
  jobs: Delayed::Job.order(:id).pluck(:tag),
}.to_json)
