//! Own permission policy of the Hive world.
//!
//! The workspace permission mode selected in an ordinary chat is a global
//! setting of the permission engine. Hive tasks run in a dedicated permission
//! session whose modes take precedence over that global setting, so chats and
//! the Hive cannot change each other's rights while they run in parallel.

use evohime_hive_contract::settings::{
    permission_session_uuid_for_project, HiveProjectPermissions,
};
use evohime_permissions::{Permission, PermissionMode};

/// Legacy fixed identifier of the single Hive permission session.
///
/// Transitional compatibility constant: kept for one release cycle while
/// callers migrate to [`session_id_for_project`].
#[deprecated(note = "use session_id_for_project(project_id) instead")]
pub const SESSION_ID: u128 = 0x4556_4f48_494d_4500_4849_5645_0000_0001;

/// Derives the stable permission session identifier for a registered `project_id`.
pub fn session_id_for_project(project_id: &str) -> u128 {
    permission_session_uuid_for_project(project_id).as_u128()
}

/// Returns permission modes derived from a project's [`HiveProjectPermissions`].
pub fn modes_for_permissions(
    permissions: HiveProjectPermissions,
) -> [(Permission, PermissionMode); 8] {
    [
        (
            Permission::FilesystemRead,
            if permissions.read {
                PermissionMode::Allow
            } else {
                PermissionMode::Deny
            },
        ),
        (
            Permission::GitRead,
            if permissions.read {
                PermissionMode::Allow
            } else {
                PermissionMode::Deny
            },
        ),
        (Permission::MemorySearch, PermissionMode::Allow),
        (
            Permission::FilesystemWrite,
            if permissions.edit {
                PermissionMode::Ask
            } else {
                PermissionMode::Deny
            },
        ),
        (
            Permission::ShellExecute,
            if permissions.run_commands {
                PermissionMode::Ask
            } else {
                PermissionMode::Deny
            },
        ),
        (
            Permission::GitWrite,
            if permissions.commit || permissions.push {
                PermissionMode::Ask
            } else {
                PermissionMode::Deny
            },
        ),
        (Permission::BrowserAccess, PermissionMode::Ask),
        (Permission::McpCall, PermissionMode::Ask),
    ]
}

/// Hive policy: reading is free; anything that mutates state or leaves the
/// workspace requires an explicit approval.
pub fn modes() -> [(Permission, PermissionMode); 8] {
    [
        (Permission::FilesystemRead, PermissionMode::Allow),
        (Permission::GitRead, PermissionMode::Allow),
        (Permission::MemorySearch, PermissionMode::Allow),
        (Permission::FilesystemWrite, PermissionMode::Ask),
        (Permission::ShellExecute, PermissionMode::Ask),
        (Permission::GitWrite, PermissionMode::Ask),
        (Permission::BrowserAccess, PermissionMode::Ask),
        (Permission::McpCall, PermissionMode::Ask),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hive_session_reads_are_allowed_and_mutations_need_approval() {
        let modes = modes();
        for (permission, mode) in modes {
            let expected = match permission {
                Permission::FilesystemRead | Permission::GitRead | Permission::MemorySearch => {
                    PermissionMode::Allow
                }
                _ => PermissionMode::Ask,
            };
            assert_eq!(mode, expected, "{permission:?}");
        }
    }
}
