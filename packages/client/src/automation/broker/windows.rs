use removent_core::{DataDirLock, DataPaths, ipc::windows::UserPipe};
use std::{io, path::PathBuf, time::Duration};
use tokio::net::windows::named_pipe::{NamedPipeClient, NamedPipeServer};

pub(super) type Client = NamedPipeClient;
pub(super) type Server = NamedPipeServer;
pub(super) struct Binding {
    _lock: DataDirLock,
}

#[derive(Clone)]
pub(super) struct Address {
    pipe: UserPipe,
    lock: PathBuf,
}

pub(super) struct Listener {
    address: UserPipe,
    pending: NamedPipeServer,
}

impl Address {
    pub(super) fn new(paths: &DataPaths, host: [u8; 32]) -> io::Result<Self> {
        let suffix = format!("automation-{}", hex::encode(host));
        Ok(Self {
            pipe: UserPipe::new(paths, &suffix)?,
            lock: paths.run_dir().join(format!("{suffix}.lock")),
        })
    }

    pub(super) async fn listen(&self) -> anyhow::Result<(Listener, Binding)> {
        let lock = DataDirLock::acquire_at(&self.lock)?;
        let deadline = tokio::time::Instant::now() + Duration::from_millis(300);
        let pending = loop {
            match self.pipe.server(true) {
                Ok(pipe) => break pipe,
                Err(error)
                    if error.kind() == io::ErrorKind::PermissionDenied
                        && tokio::time::Instant::now() < deadline =>
                {
                    // The previous owner may still be dropping its cancelled task.
                    tokio::time::sleep(Duration::from_millis(15)).await;
                }
                Err(error) => return Err(error.into()),
            }
        };
        Ok((
            Listener {
                address: self.pipe.clone(),
                pending,
            },
            Binding { _lock: lock },
        ))
    }

    pub(super) async fn connect(&self) -> io::Result<Client> {
        self.pipe.connect().await
    }
}

impl Listener {
    pub(super) async fn accept(&mut self) -> io::Result<Server> {
        self.pending.connect().await?;
        // Keep an unconnected instance available while serving established clients.
        let next = self.address.server(false)?;
        Ok(std::mem::replace(&mut self.pending, next))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automation::broker::{Preview, preview};
    use std::sync::Arc;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        sync::watch,
    };

    #[tokio::test]
    async fn named_pipe_preview_delivers_frames_without_owning_the_transport() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths {
            root: dir.path().into(),
        };
        let address = Address::new(&paths, [7; 32]).unwrap();
        let (mut listener, binding) = address.listen().await.unwrap();
        assert!(address.listen().await.is_err());
        let (server, client) = tokio::try_join!(listener.accept(), address.connect()).unwrap();
        let (mut control, mut controller) =
            tokio::try_join!(listener.accept(), address.connect()).unwrap();
        let (frames, latest) = watch::channel(Some(Arc::new(crate::DecodedFrame {
            width: 2,
            height: 2,
            pts_us: 1,
            data: vec![42; 16],
            surface: None,
        })));
        let service = tokio::spawn(preview::serve(server, latest));
        let mut viewer = Preview(client);
        let frame = tokio::time::timeout(Duration::from_secs(3), viewer.next_frame())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(frame.data, vec![42; 16]);
        drop(viewer);
        tokio::time::timeout(Duration::from_secs(3), service)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        controller.write_u32_le(71).await.unwrap();
        assert_eq!(control.read_u32_le().await.unwrap(), 71);
        drop((control, controller, frames, listener, binding));
        let (_restarted, _lock) = address.listen().await.unwrap();
    }
}
