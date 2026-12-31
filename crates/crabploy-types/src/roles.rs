//! Roles and the one permission table (ADR 0030). Every permission check in the daemon and every
//! message in the CLI comes from here: change the matrix in `Action::min_role` and nowhere else.

use serde::{Deserialize, Serialize};

/// What an account or API key may do. The order is the order of power: `Developer` < `Admin` <
/// `Owner`.
///
/// - **Owner**: the first account (made with the setup code). Everything an Admin can do, plus
///   managing Admins and roles, backups, restores and server settings. There is always one.
/// - **Admin**: runs the projects: destroy apps, read and edit env values, API keys, invite and
///   manage Developers, read the full audit log.
/// - **Developer**: ships code: deploy, rollback, logs, status, previews. Sees env names, not values,
///   and the activity feed without IP addresses (ADR 0035).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// `member` is the old name and still reads as this.
    #[serde(alias = "member")]
    Developer,
    Admin,
    Owner,
}

impl Role {
    pub const ALL: [Role; 3] = [Role::Owner, Role::Admin, Role::Developer];

    pub fn as_str(self) -> &'static str {
        match self {
            Role::Owner => "owner",
            Role::Admin => "admin",
            Role::Developer => "developer",
        }
    }

    /// `owner`, `admin`, `developer`; the old name `member` means `developer`.
    pub fn parse(s: &str) -> Option<Role> {
        match s {
            "owner" => Some(Role::Owner),
            "admin" => Some(Role::Admin),
            "developer" | "member" => Some(Role::Developer),
            _ => None,
        }
    }

    /// "the Admin role", for messages.
    pub fn title(self) -> &'static str {
        match self {
            Role::Owner => "Owner",
            Role::Admin => "Admin",
            Role::Developer => "Developer",
        }
    }
}

impl std::fmt::Display for Role {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Something a role may or may not do. One value per row of the matrix in ADR 0030.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    /// Deploy, redeploy.
    Deploy,
    Rollback,
    /// Read an app's logs.
    Logs,
    /// `status` and the list of deploys.
    Status,
    /// Create previews, destroy previews, run `cleanup`.
    Previews,
    /// See which env variables an app has, and where they apply, but not the values.
    EnvNames,
    EnvRead,
    EnvEdit,
    /// Destroy a real (non-preview) app.
    DestroyApp,
    ManageKeys,
    ReadAudit,
    /// Invite Developers, remove them, reset their passwords, end their sessions.
    ManageDevelopers,
    /// Manage Admins and Owners, and change roles.
    ManageAdmins,
    /// Backups, restores and server settings.
    ServerAdmin,
    /// List the repositories the GitHub App can reach, connect an app to one, disconnect it
    /// (ADR 0037). Setting the GitHub App up is `ServerAdmin`.
    GitConnect,
    /// See the server setup checklist (ADR 0043). Changing what it lists is `ServerAdmin`, or a
    /// shell on the server.
    ServerSetup,
    /// See what can be cleaned up on the server, clean it up, and turn the daily run on or off
    /// (ADR 0047).
    CleanServer,
    /// Put an app on the server's own network (ADR 0048). Once it is there, `Deploy` is enough.
    HostNetwork,
}

impl Action {
    pub const ALL: [Action; 18] = [
        Action::Deploy,
        Action::Rollback,
        Action::Logs,
        Action::Status,
        Action::Previews,
        Action::EnvNames,
        Action::EnvRead,
        Action::EnvEdit,
        Action::DestroyApp,
        Action::ManageKeys,
        Action::ReadAudit,
        Action::ManageDevelopers,
        Action::ManageAdmins,
        Action::ServerAdmin,
        Action::GitConnect,
        Action::ServerSetup,
        Action::CleanServer,
        Action::HostNetwork,
    ];

    /// The least powerful role that may do this. THE permission table.
    pub fn min_role(self) -> Role {
        use Action::*;
        match self {
            // ReadAudit: everyone reads the activity feed (ADR 0035); Developers get it without
            // the IP addresses and token ids (see `crabployd::accounts::audit`).
            Deploy | Rollback | Logs | Status | Previews | EnvNames | ReadAudit => Role::Developer,
            EnvRead | EnvEdit | DestroyApp | ManageKeys | ManageDevelopers | GitConnect
            | ServerSetup | CleanServer | HostNetwork => Role::Admin,
            ManageAdmins | ServerAdmin => Role::Owner,
        }
    }

    /// The permission in words, for "this needs ..." messages.
    pub fn describe(self) -> &'static str {
        use Action::*;
        match self {
            Deploy => "deploy",
            Rollback => "roll back",
            Logs => "read logs",
            Status => "see status",
            Previews => "manage previews",
            EnvNames => "see env names",
            EnvRead => "read env values",
            EnvEdit => "edit envs",
            DestroyApp => "destroy an app",
            ManageKeys => "manage API keys",
            ReadAudit => "read the audit log",
            ManageDevelopers => "invite and manage Developers",
            ManageAdmins => "manage Admins and change roles",
            ServerAdmin => "run backups and restores or change server settings",
            GitConnect => "connect apps to GitHub repositories",
            ServerSetup => "see the server setup checklist",
            CleanServer => "clean up the server",
            HostNetwork => "put an app on the server's network",
        }
    }
}

/// May `role` do `action`?
pub fn can(role: Role, action: Action) -> bool {
    role >= action.min_role()
}

/// The error text for a refused action: what was missing and who can do it. `owner` is the
/// account name of the Owner, when known.
pub fn denied_message(role: Role, action: Action, owner: Option<&str>) -> String {
    let need = action.min_role();
    let who = match (need, owner) {
        (Role::Owner, Some(o)) => format!("Ask the Owner, {o}."),
        (Role::Owner, None) => "Ask the Owner.".to_owned(),
        (_, Some(o)) => format!("Ask an Admin or the Owner, {o}."),
        (_, None) => "Ask an Admin or the Owner.".to_owned(),
    };
    format!(
        "This needs the {} role to {} (you are a {}). {who}",
        need.title(),
        action.describe(),
        role.title()
    )
}

/// May `actor` manage (remove, reset the password of, end the sessions of) an account that has
/// the role `target`? Nobody manages the Owner: ownership moves with a transfer.
pub fn can_manage_account(actor: Role, target: Role) -> bool {
    match target {
        Role::Developer => can(actor, Action::ManageDevelopers),
        Role::Admin => can(actor, Action::ManageAdmins),
        Role::Owner => false,
    }
}

/// May `actor` give an account (or its invitation) the role `new`? The Owner role is never
/// assigned this way: `transfer-owner` moves it.
pub fn can_assign(actor: Role, new: Role) -> bool {
    match new {
        Role::Developer => can(actor, Action::ManageDevelopers),
        Role::Admin => can(actor, Action::ManageAdmins),
        Role::Owner => false,
    }
}

/// An API key never has more power than the account that made it, and is never an Owner.
pub fn key_role_allowed(creator: Role, key: Role) -> bool {
    key != Role::Owner && key <= creator
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The matrix of ADR 0030, cell by cell: (action, owner, admin, developer).
    const MATRIX: [(Action, bool, bool, bool); 18] = [
        (Action::Deploy, true, true, true),
        (Action::Rollback, true, true, true),
        (Action::Logs, true, true, true),
        (Action::Status, true, true, true),
        (Action::Previews, true, true, true),
        (Action::EnvNames, true, true, true),
        (Action::EnvRead, true, true, false),
        (Action::EnvEdit, true, true, false),
        (Action::DestroyApp, true, true, false),
        (Action::ManageKeys, true, true, false),
        (Action::ReadAudit, true, true, true),
        (Action::ManageDevelopers, true, true, false),
        (Action::ManageAdmins, true, false, false),
        (Action::ServerAdmin, true, false, false),
        (Action::GitConnect, true, true, false),
        (Action::ServerSetup, true, true, false),
        (Action::CleanServer, true, true, false),
        (Action::HostNetwork, true, true, false),
    ];

    #[test]
    fn every_cell_of_the_matrix() {
        assert_eq!(
            MATRIX.len(),
            Action::ALL.len(),
            "a new action needs a row here"
        );
        for (action, owner, admin, dev) in MATRIX {
            assert_eq!(can(Role::Owner, action), owner, "owner {action:?}");
            assert_eq!(can(Role::Admin, action), admin, "admin {action:?}");
            assert_eq!(can(Role::Developer, action), dev, "developer {action:?}");
        }
        for a in Action::ALL {
            assert!(
                MATRIX.iter().any(|(m, ..)| *m == a),
                "{a:?} is in the matrix"
            );
        }
    }

    #[test]
    fn a_higher_role_can_do_everything_a_lower_one_can() {
        for a in Action::ALL {
            if can(Role::Developer, a) {
                assert!(can(Role::Admin, a) && can(Role::Owner, a));
            }
            if can(Role::Admin, a) {
                assert!(can(Role::Owner, a));
            }
        }
    }

    #[test]
    fn roles_parse_print_and_keep_the_old_name() {
        for r in Role::ALL {
            assert_eq!(Role::parse(r.as_str()), Some(r));
        }
        assert_eq!(Role::parse("member"), Some(Role::Developer), "the old name");
        assert_eq!(Role::parse("root"), None);
        assert_eq!(
            serde_json::to_string(&Role::Developer).unwrap(),
            "\"developer\""
        );
        assert_eq!(
            serde_json::from_str::<Role>("\"member\"").unwrap(),
            Role::Developer,
            "an old client or file that says member still works"
        );
        assert!(Role::Developer < Role::Admin && Role::Admin < Role::Owner);
    }

    #[test]
    fn who_manages_whom() {
        use Role::*;
        // developers
        assert!(can_manage_account(Owner, Developer) && can_manage_account(Admin, Developer));
        assert!(!can_manage_account(Developer, Developer));
        // admins
        assert!(can_manage_account(Owner, Admin));
        assert!(!can_manage_account(Admin, Admin) && !can_manage_account(Developer, Admin));
        // nobody manages the owner
        for actor in Role::ALL {
            assert!(!can_manage_account(actor, Owner), "{actor:?} on the owner");
        }
        // assigning
        assert!(can_assign(Owner, Admin) && can_assign(Owner, Developer));
        assert!(can_assign(Admin, Developer) && !can_assign(Admin, Admin));
        assert!(!can_assign(Developer, Developer));
        for actor in Role::ALL {
            assert!(
                !can_assign(actor, Owner),
                "the owner role moves by transfer only"
            );
        }
    }

    #[test]
    fn a_key_never_outranks_its_creator_or_becomes_an_owner() {
        use Role::*;
        assert!(key_role_allowed(Owner, Admin) && key_role_allowed(Owner, Developer));
        assert!(!key_role_allowed(Owner, Owner));
        assert!(key_role_allowed(Admin, Admin) && key_role_allowed(Admin, Developer));
        assert!(!key_role_allowed(Admin, Owner));
        assert!(key_role_allowed(Developer, Developer) && !key_role_allowed(Developer, Admin));
    }

    #[test]
    fn a_refusal_names_the_role_the_permission_and_who_to_ask() {
        let m = denied_message(Role::Developer, Action::ManageKeys, Some("carlo"));
        assert!(
            m.contains("Admin role") && m.contains("manage API keys"),
            "{m}"
        );
        assert!(
            m.contains("you are a Developer") && m.contains("carlo"),
            "{m}"
        );
        let m = denied_message(Role::Admin, Action::ServerAdmin, Some("carlo"));
        assert!(
            m.contains("Owner role") && m.contains("Ask the Owner, carlo"),
            "{m}"
        );
        let m = denied_message(Role::Admin, Action::ManageAdmins, None);
        assert!(m.ends_with("Ask the Owner."), "{m}");
    }
}
