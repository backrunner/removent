use removent_core::{DataDirLock, DataPaths};
use std::{
    io,
    os::unix::fs::{FileTypeExt, PermissionsExt},
    path::PathBuf,
};
use tokio::net::{UnixListener, UnixStream};

pub(super) type Client = UnixStream;
pub(super) type Server = UnixStream;

#[derive(Clone)]
pub(super) struct Address(PathBuf);

pub(super) struct Binding {
    path: PathBuf,
    _lock: DataDirLock,
}

impl Drop for Binding {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

pub(super) struct Listener(UnixListener);

impl Address {
    pub(super) fn new(paths: &DataPaths, host: [u8; 32]) -> io::Result<Self> {
        Ok(Self(
            paths
                .run_dir()
                .join(format!("cu-{}.sock", hex::encode(&host[..8]))),
        ))
    }

    pub(super) async fn listen(&self) -> anyhow::Result<(Listener, Binding)> {
        let path = &self.0;
        let lock = DataDirLock::acquire_at(&path.with_extension("lock"))?;
        if let Ok(meta) = std::fs::symlink_metadata(path) {
            anyhow::ensure!(
                meta.file_type().is_socket(),
                "Unexpected automation socket path"
            );
            std::fs::remove_file(path)?;
        }
        let listener = UnixListener::bind(path)?;
        let binding = Binding {
            path: path.clone(),
            _lock: lock,
        };
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        Ok((Listener(listener), binding))
    }

    pub(super) async fn connect(&self) -> io::Result<Client> {
        let stream = UnixStream::connect(&self.0).await?;
        if !same_user(&stream) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Automation broker belongs to another user",
            ));
        }
        Ok(stream)
    }
}

impl Listener {
    pub(super) async fn accept(&mut self) -> io::Result<Server> {
        loop {
            let (stream, _) = self.0.accept().await?;
            if same_user(&stream) {
                return Ok(stream);
            }
        }
    }
}

fn same_user(stream: &UnixStream) -> bool {
    stream
        .peer_cred()
        .is_ok_and(|cred| cred.uid() == unsafe { libc::geteuid() })
}
