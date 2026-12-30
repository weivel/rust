//! An endpoint two programs of a test meet at.

use std::path::{Path, PathBuf};

/// An endpoint of one test alone, a socket's in a directory only its user reaches, whose path is short enough for one.
pub(crate) struct Endpoint {
    sockets: Option<PathBuf>,
    pub(crate) name: String,
}

impl Endpoint {
    pub(crate) fn make(test: &str) -> Endpoint {
        let unique = format!("weivel-rust-{test}-{}", std::process::id());
        if cfg!(windows) {
            return Endpoint {
                sockets: None,
                name: format!(r"\\.\pipe\{unique}"),
            };
        }
        let sockets = Path::new("/tmp").join(unique);
        let _ = std::fs::remove_dir_all(&sockets);
        std::fs::create_dir_all(&sockets).expect("the sockets' directory is made");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&sockets, std::fs::Permissions::from_mode(0o700))
                .expect("the sockets' directory is the user's alone");
        }
        Endpoint {
            name: sockets.join("a").to_string_lossy().into_owned(),
            sockets: Some(sockets),
        }
    }

    pub(crate) fn in_json(&self) -> String {
        self.name.replace('\\', "\\\\")
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        if let Some(sockets) = &self.sockets {
            let _ = std::fs::remove_dir_all(sockets);
        }
    }
}
