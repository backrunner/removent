use removent_core::{DataDirLock, DataPaths};
use std::{
    io,
    os::unix::{
        fs::{FileTypeExt, PermissionsExt, symlink},
        net::SocketAddr,
    },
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

    // sockaddr_un limits the spelling used by bind/connect, not the location
    // of the socket inode. Keep the socket, lock and cleanup in the data dir.
    fn socket_path(&self) -> io::Result<(PathBuf, Option<tempfile::TempDir>)> {
        if SocketAddr::from_pathname(&self.0).is_ok() {
            return Ok((self.0.clone(), None));
        }
        let alias = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")?;
        let run = alias.path().join("r");
        symlink(std::path::absolute(self.0.parent().unwrap())?, &run)?;
        Ok((run.join(self.0.file_name().unwrap()), Some(alias)))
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
        let (socket_path, _alias) = self.socket_path()?;
        let listener = UnixListener::bind(socket_path)?;
        let binding = Binding {
            path: path.clone(),
            _lock: lock,
        };
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        Ok((Listener(listener), binding))
    }

    pub(super) async fn connect(&self) -> io::Result<Client> {
        let (path, _alias) = self.socket_path()?;
        let stream = UnixStream::connect(path).await?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn broker_works_in_a_long_custom_data_directory() {
        let temp = tempfile::tempdir().unwrap();
        let paths = DataPaths {
            root: temp.path().join("long-directory".repeat(10)),
        };
        paths.ensure_layout().unwrap();
        let address = Address::new(&paths, [7; 32]).unwrap();
        let (mut listener, binding) = address.listen().await.unwrap();
        let peer = Address::new(&paths, [7; 32]).unwrap();
        let (_server, _client) = tokio::try_join!(listener.accept(), peer.connect()).unwrap();
        assert!(peer.listen().await.is_err());
        drop((listener, binding));
        assert_eq!(
            peer.connect().await.unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }
}
