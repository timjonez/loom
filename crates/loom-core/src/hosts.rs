use crate::models::{Host, HostKind};

pub fn local_host() -> Host {
    Host {
        id: "local".into(),
        name: "local".into(),
        kind: HostKind::Local,
        ssh_uri: None,
        rex_enabled: true,
        default_repo_root: None,
    }
}
