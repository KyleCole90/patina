//! `Attachment#set_policy` (app/models/attachment.rb).

use crate::Policy;
use crate::facts::CourseState;
use crate::files_facts::{Attachment, AttachmentLock, FileContext};
use crate::ids::UserId;
use crate::rules::{Model, ObjKey, Rule};

impl Model for Attachment {
    fn rules() -> &'static [Rule<Attachment>] {
        RULES
    }
    fn key(&self) -> ObjKey {
        ObjKey::Attachment(self.id)
    }
    crate::model_rights!();
}

static RULES: &[Rule<Attachment>] = &[
    // given { |user, session| context&.grants_right?(:manage_files_edit) && !associated_with_submission? && (!folder || folder.grants_right?(:manage_contents)) }
    // can :read and can :update
    Rule::Given {
        when: |p, a, u| {
            p.file_context_grants(a.context, u, "manage_files_edit")
                && !p.attachment_associated_with_submission(a)
                && p.attachment_folder_allows(a, u, "manage_contents")
        },
        can: &["read", "update"],
    },
    // given { |user, session| context&.grants_right?(:manage_files_delete) && !associated_with_submission? && (!folder || folder.grants_right?(:manage_contents)) }
    // can :read and can :delete
    Rule::Given {
        when: |p, a, u| {
            p.file_context_grants(a.context, u, "manage_files_delete")
                && !p.attachment_associated_with_submission(a)
                && p.attachment_folder_allows(a, u, "manage_contents")
        },
        can: &["read", "delete"],
    },
    // given { |user, session| context&.grants_right?(:manage_files_add) }
    // can :read and can :create and can :download and can :read_as_admin
    Rule::Given {
        when: |p, a, u| p.file_context_grants(a.context, u, "manage_files_add"),
        can: &["read", "create", "download", "read_as_admin"],
    },
    // given { public? }
    // can :read and can :download
    Rule::Given {
        when: |_, a, _| a.is_public(),
        can: &["read", "download"],
    },
    // given { |user, session| user_can_read_through_context?(user, session, through_assessment: false) }
    // can :read
    Rule::Given {
        when: |p, a, u| p.attachment_can_read_through_context(a, u),
        can: &["read"],
    },
    // given { |user, session| context&.grants_right?(user, session, :read_as_admin) }
    // can :read_as_admin
    Rule::Given {
        when: |p, a, u| p.file_context_grants(a.context, u, "read_as_admin"),
        can: &["read_as_admin"],
    },
    // given { |user, session| user_can_read_through_context?(user, session) && !locked_for?(user, check_policies: true) }
    // can :read and can :download
    Rule::Given {
        when: |p, a, u| {
            p.attachment_can_read_through_context(a, u)
                && p.attachment_locked_for(a, u, true).is_none()
        },
        can: &["read", "download"],
    },
    // given { |user| user && attachment_associations.joins(:submission).where(submissions: { user: }).exists? }
    // can :read
    Rule::Given {
        when: |p, a, u| {
            u.is_some_and(|uid| {
                p.facts
                    .files
                    .attachment_submission_users
                    .contains(&(a.id, uid))
            })
        },
        can: &["read"],
    },
    // given { |user| owner = self.user; context_type == "Assignment" && user == owner }
    // can :attach_to_submission_comment
    Rule::Given {
        when: |_, a, u| {
            matches!(a.context, FileContext::Assignment(_)) && u.is_some() && a.user_id == u
        },
        can: &["attach_to_submission_comment"],
    },
    // given { |user, session| user && context.is_a?(Course) && context.grants_right?(:manage_files_edit) && Account.site_admin.feature_enabled?(:differentiated_files) }
    // can :manage_assign_to
    Rule::Given {
        when: |p, a, u| {
            u.is_some()
                && matches!(a.context, FileContext::Course(_))
                && p.file_context_grants(a.context, u, "manage_files_edit")
                && p.feature_enabled(p.site_admin(), "differentiated_files")
        },
        can: &["manage_assign_to"],
    },
    // given { |user| grants_right?(user, :update) }
    // can :add_captions / :delete_captions
    Rule::Given {
        when: |p, a, u| p.grants(a, u, "update"),
        can: &["add_captions", "delete_captions"],
    },
];

impl Policy<'_> {
    fn attachment_associated_with_submission(&self, a: &Attachment) -> bool {
        self.facts
            .files
            .submission_associated_attachments
            .contains(&a.id)
    }

    fn attachment_folder_allows(
        &self,
        a: &Attachment,
        user: Option<UserId>,
        right: &str,
    ) -> bool {
        match a.folder_id {
            None => true,
            Some(fid) => match self.facts.files.folders.get(&fid) {
                Some(folder) => self.grants(folder, user, right),
                None => true,
            },
        }
    }

    /// `Attachment#hidden?`: `file_state == "hidden" || folder&.hidden?`
    pub fn attachment_hidden(&self, a: &Attachment) -> bool {
        if a.file_state == "hidden" {
            return true;
        }
        a.folder_id
            .and_then(|fid| self.facts.files.folders.get(&fid))
            .is_some_and(|f| self.folder_hidden(f))
    }

    /// `Attachment#computed_visibility_level`
    pub fn attachment_computed_visibility_level(&self, a: &Attachment) -> Option<String> {
        let FileContext::Course(cid) = a.context else {
            return None;
        };
        let course = self.facts.courses.get(&cid)?;
        if course.state != CourseState::Available {
            return Some("context".into());
        }
        let mut vl = if a.visibility_level.is_empty() {
            "inherit".to_string()
        } else {
            a.visibility_level.clone()
        };
        if vl == "inherit" {
            vl = self.course_files_visibility(course);
        }
        if vl == "course" {
            vl = "context".into();
        }
        Some(vl)
    }

    /// `Attachment#user_can_read_through_context?`
    pub fn attachment_can_read_through_context(
        &self,
        a: &Attachment,
        user: Option<UserId>,
    ) -> bool {
        match a.context {
            FileContext::Course(cid) => {
                let Some(course) = self.facts.courses.get(&cid) else {
                    return false;
                };
                if self.grants(course, user, "read_as_member") {
                    return true;
                }
                let vl = self
                    .attachment_computed_visibility_level(a)
                    .unwrap_or_default();
                self.course_unenrolled_can_read(course, user, &vl)
            }
            FileContext::Assignment(aid) => {
                let Some(asgn) = self.facts.coursework.assignments.get(&aid) else {
                    return false;
                };
                if user.is_some() && a.user_id == user {
                    return true;
                }
                if self.grants(asgn, user, "grade") {
                    return true;
                }
                if let Some(uid) = user {
                    if self
                        .facts
                        .files
                        .assignment_submission_attachments
                        .get(&(a.id, uid))
                        .copied()
                        .unwrap_or(false)
                    {
                        return true;
                    }
                }
                false
            }
            _ => self.file_context_grants(a.context, user, "read"),
        }
    }

    /// `Attachment#locked_for?(user, check_policies:)`
    pub fn attachment_locked_for(
        &self,
        a: &Attachment,
        user: Option<UserId>,
        check_policies: bool,
    ) -> Option<AttachmentLock> {
        if check_policies && self.grants(a, user, "read_as_admin") {
            return None;
        }
        if a.locked || self.folder_id_locked(a.folder_id) {
            return Some(AttachmentLock::ManuallyLocked);
        }
        let now = self.now();
        if let Some(unlock_at) = a.unlock_at {
            if unlock_at > now.into() {
                return Some(AttachmentLock::UnlockAt(unlock_at));
            }
        }
        if let Some(lock_at) = a.lock_at {
            if lock_at < now.into() {
                return Some(AttachmentLock::LockAt(lock_at));
            }
        }
        if a.could_be_locked {
            if let Some(tags) = self.facts.files.attachment_module_tags.get(&a.id) {
                if !tags.is_empty() {
                    let mut all_locked = true;
                    let mut first_lock = None;
                    for tag in tags {
                        let course_admin = self
                            .facts
                            .courses
                            .get(&tag.course_id)
                            .is_some_and(|c| self.grants(c, user, "read_as_admin"));
                        let unpublished = tag.module_workflow_state != "active";
                        let future_unlock = tag.module_unlock_at.is_some_and(|t| t > now.into());
                        let gated = tag.has_prerequisites
                            || (tag.require_sequential_progress && tag.has_completion_requirements);
                        let resolved = self.facts.files.gated_tag_locks.get(&tag.tag_id).copied();
                        let complex = !unpublished && gated && resolved.is_none();
                        let locked = if course_admin {
                            false
                        } else if unpublished || future_unlock {
                            true
                        } else if gated {
                            resolved.unwrap_or(true)
                        } else {
                            false
                        };
                        if !locked {
                            all_locked = false;
                            break;
                        }
                        if first_lock.is_none() {
                            first_lock = Some(AttachmentLock::ContextModule {
                                id: tag.module_id,
                                name: tag.module_name.clone(),
                                context_type: "Course",
                                context_id: tag.course_id.0,
                                workflow_state: tag.module_workflow_state.clone(),
                                unlock_at: tag.module_unlock_at,
                                complex,
                            });
                        } else if complex {
                            // A later prerequisite can still open the file. Keep
                            // the first module for the eventual lock explanation.
                            if let Some(AttachmentLock::ContextModule { complex, .. }) = &mut first_lock {
                                *complex = true;
                            }
                        }
                    }
                    if all_locked {
                        return first_lock;
                    }
                }
            }
        }
        None
    }
}
