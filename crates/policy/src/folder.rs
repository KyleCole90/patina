//! `Folder#set_policy` (app/models/folder.rb).

use crate::Policy;
use crate::files_facts::{FileContext, Folder};
use crate::ids::UserId;
use crate::rules::{Model, ObjKey, Rule};

impl Model for Folder {
    fn rules() -> &'static [Rule<Folder>] {
        RULES
    }
    fn key(&self) -> ObjKey {
        ObjKey::Folder(self.id)
    }
    crate::model_rights!();
}

const GRANULAR_FILE_PERMS: &[&str] = &[
    "manage_files_add",
    "manage_files_delete",
    "manage_files_edit",
];

static RULES: &[Rule<Folder>] = &[
    // given { |user, session| visible? && context.grants_right?(user, session, :read_files) }
    // can :read
    Rule::Given {
        when: |p, f, u| p.folder_visible(f) && p.file_context_grants(f.context, u, "read_files"),
        can: &["read"],
    },
    // given { |user, session| context.grants_right?(user, session, :read_as_admin) }
    // can :read_as_admin, :read_contents, :read_contents_for_export
    Rule::Given {
        when: |p, f, u| p.file_context_grants(f.context, u, "read_as_admin"),
        can: &["read_as_admin", "read_contents", "read_contents_for_export"],
    },
    // given { |user, session| visible? && !locked? && context.grants_right?(user, session, :read_files)
    //         && !(context.is_a?(Course) && context.tab_hidden?(Course::TAB_FILES)) }
    // can :read_contents
    Rule::Given {
        when: |p, f, u| {
            p.folder_visible(f)
                && !p.folder_locked(f)
                && p.file_context_grants(f.context, u, "read_files")
                && !p.folder_files_tab_hidden(f)
        },
        can: &["read_contents"],
    },
    // given { |user, session| !locked? && context.grants_right?(user, session, :read_files) }
    // can :read_contents_for_export
    Rule::Given {
        when: |p, f, u| !p.folder_locked(f) && p.file_context_grants(f.context, u, "read_files"),
        can: &["read_contents_for_export"],
    },
    // given { |user, session| context.grants_any_right?(user, session, :manage_files_add, :manage_files_delete, :manage_files_edit) }
    // can :read and can :read_contents
    Rule::Given {
        when: |p, f, u| p.file_context_grants_any(f.context, u, GRANULAR_FILE_PERMS),
        can: &["read", "read_contents"],
    },
    // given { |user, session| !for_submissions? && context.grants_right?(user, session, :manage_files_add) }
    // can :create and can :manage_contents
    Rule::Given {
        when: |p, f, u| {
            !f.for_submissions() && p.file_context_grants(f.context, u, "manage_files_add")
        },
        can: &["create", "manage_contents"],
    },
    // given { |user, session| !for_submissions? && context.grants_right?(user, session, :manage_files_edit) }
    // can :update and can :manage_contents
    Rule::Given {
        when: |p, f, u| {
            !f.for_submissions() && p.file_context_grants(f.context, u, "manage_files_edit")
        },
        can: &["update", "manage_contents"],
    },
    // given { |user, session| !for_submissions? && context.grants_right?(user, session, :manage_files_delete) }
    // can :delete and can :manage_contents
    Rule::Given {
        when: |p, f, u| {
            !f.for_submissions() && p.file_context_grants(f.context, u, "manage_files_delete")
        },
        can: &["delete", "manage_contents"],
    },
];

impl Policy<'_> {
    /// `Folder#visible?`: `workflow_state == "visible" && (!parent_folder || parent_folder.visible?)`
    pub fn folder_visible(&self, f: &Folder) -> bool {
        if f.workflow_state != "visible" {
            return false;
        }
        match f.parent_folder_id {
            None => true,
            Some(pid) => self
                .facts
                .files
                .folders
                .get(&pid)
                .is_none_or(|p| self.folder_visible(p)),
        }
    }

    /// `Folder#hidden?`: `workflow_state == "hidden" || parent_folder&.hidden?`
    pub fn folder_hidden(&self, f: &Folder) -> bool {
        if f.workflow_state == "hidden" {
            return true;
        }
        match f.parent_folder_id {
            None => false,
            Some(pid) => self
                .facts
                .files
                .folders
                .get(&pid)
                .is_some_and(|p| self.folder_hidden(p)),
        }
    }

    /// `Folder#locked?`: `locked || (lock_at && now > lock_at) || (unlock_at && now < unlock_at) || parent_folder&.locked?`
    pub fn folder_locked(&self, f: &Folder) -> bool {
        let now = self.now();
        if f.locked
            || f.lock_at.is_some_and(|t| t < now.into())
            || f.unlock_at.is_some_and(|t| t > now.into())
        {
            return true;
        }
        match f.parent_folder_id {
            None => false,
            Some(pid) => self
                .facts
                .files
                .folders
                .get(&pid)
                .is_some_and(|p| self.folder_locked(p)),
        }
    }

    /// `Folder.is_locked?(folder_id)`
    pub fn folder_id_locked(&self, folder_id: Option<i64>) -> bool {
        folder_id
            .and_then(|id| self.facts.files.folders.get(&id))
            .is_some_and(|f| self.folder_locked(f))
    }

    /// `context.is_a?(Course) && context.tab_hidden?(Course::TAB_FILES)`
    fn folder_files_tab_hidden(&self, f: &Folder) -> bool {
        match f.context {
            FileContext::Course(cid) => self
                .facts
                .files
                .course_files_tab_hidden
                .get(&cid)
                .copied()
                .unwrap_or(false),
            _ => false,
        }
    }

    /// `Api::V1::Attachment#can_view_hidden_files?(context, user)`
    pub fn can_view_hidden_files(&self, ctx: FileContext, user: Option<UserId>) -> bool {
        self.file_context_grants_any(
            ctx,
            user,
            &[
                "read_as_admin",
                "manage_contents",
                "manage_files_add",
                "manage_files_delete",
                "manage_files_edit",
            ],
        )
    }
}
