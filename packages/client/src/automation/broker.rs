//! Same-user bridge to an already established controller session.
//! Each attachment is pinned to a random session generation; it never silently follows reconnects.
use super::*;
use removent_net::RvpConnection;
use removent_proto::automation::{
    Command, Failure, MAX_REQUEST_BYTES, MAX_RESPONSE_BYTES, Request, Response, VERSION,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
mod preview;
pub use preview::Preview;
#[cfg_attr(unix, path = "broker/unix.rs")]
#[cfg_attr(windows, path = "broker/windows.rs")]
mod transport;
use transport::Address;

#[derive(Clone, Serialize, Deserialize)]
pub struct Info {
    pub generation: String,
    pub fingerprint: String,
    pub features: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_codec: Option<String>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
    generation: Option<String>,
    request: Option<Request>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    preview: bool,
}
#[derive(Serialize, Deserialize)]
struct Reply {
    info: Info,
    response: Option<Response>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    preview: bool,
}

pub struct Publisher {
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Publisher {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn missing_broker(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
    )
}

impl Publisher {
    pub async fn start(
        paths: &DataPaths,
        conn: RvpConnection,
        features: u64,
    ) -> anyhow::Result<Self> {
        Self::start_inner(paths, conn, features, || None).await
    }

    pub async fn start_preview(
        paths: &DataPaths,
        conn: RvpConnection,
        features: u64,
        codec: String,
        frames: removent_core::latest::Receiver<crate::DecodedFrame>,
    ) -> anyhow::Result<Self> {
        Self::start_inner(paths, conn, features, || {
            Some(preview::Source { codec, frames })
        })
        .await
    }

    pub(super) async fn for_session(
        paths: &DataPaths,
        session: &mut ClientSession,
    ) -> anyhow::Result<Self> {
        Self::start_inner(paths, session.conn.clone(), session.host_features, || {
            let (_, placeholder) = removent_core::latest::channel();
            Some(preview::Source {
                codec: format!("{:?}", session.negotiated.video.codec),
                frames: std::mem::replace(&mut session.decoded_bgra_rx, placeholder),
            })
        })
        .await
    }

    async fn start_inner(
        paths: &DataPaths,
        conn: RvpConnection,
        features: u64,
        preview: impl FnOnce() -> Option<preview::Source>,
    ) -> anyhow::Result<Self> {
        paths.ensure_layout()?;
        let host = conn.peer_fingerprint().context("Peer identity missing")?;
        let (listener, binding) = Address::new(paths, host)?.listen().await?;
        let preview = preview();
        let mut info = Info {
            generation: hex::encode(rand::random::<[u8; 16]>()),
            fingerprint: hex::encode(host),
            features,
            preview_codec: preview.as_ref().map(|source| source.codec.clone()),
        };
        let task = tokio::spawn(async move {
            // Release the address when the RVP connection ends, even if a
            // disconnected MCP entry still holds its Publisher handle.
            let _binding = binding;
            let mut listener = listener;
            let mut tasks = tokio::task::JoinSet::new();
            let (frames_tx, frames_rx) = tokio::sync::watch::channel(None);
            let lease = Arc::new(tokio::sync::Semaphore::new(1));
            let viewers = Arc::new(tokio::sync::Semaphore::new(2));
            let intake = async move {
                if let Some(mut source) = preview {
                    while let Some(frame) = source.frames.recv().await {
                        if preview::valid(&frame) {
                            frames_tx.send_replace(Some(Arc::new(frame)));
                        }
                    }
                }
            };
            tokio::pin!(intake);
            loop {
                tokio::select! {biased;
                    _=conn.inner().closed()=>break,
                    Some(_)=tasks.join_next(),if !tasks.is_empty()=>{},
                    _ = &mut intake, if info.preview_codec.is_some() => info.preview_codec = None,
                    accepted=listener.accept(),if tasks.len()<8=>{
                        let Ok(mut socket)=accepted else{break};
                        let mut info=info.clone();let conn=conn.clone();let lease=lease.clone();
                        let frames = frames_rx.clone();let viewers = viewers.clone();
                        tasks.spawn(async move{
                            let Ok(Ok(call)) = tokio::time::timeout(Duration::from_secs(2), read::<Call>(&mut socket,MAX_REQUEST_BYTES+1024)).await else { return; };
                            if frames.has_changed().is_err() {
                                info.preview_codec = None;
                            }
                            if call.preview {
                                let permit = viewers.try_acquire_owned();
                                let allowed = call.request.is_none() && call.generation.as_deref() == Some(&info.generation)
                                    && info.preview_codec.is_some() && permit.is_ok();
                                let reply = Reply { info, response: None, preview: allowed };
                                if tokio::time::timeout(Duration::from_secs(2), write(&mut socket, &reply, 4096)).await.is_ok_and(|result| result.is_ok()) && allowed {
                                    let _permit = permit.ok();
                                    let _ = preview::serve(socket, frames).await;
                                }
                                return;
                            }
                            let work=async{
                                let response=if let Some(request)=call.request {
                                    let permit = if call.generation.as_deref() != Some(&info.generation) {
                                        Err(Failure::new("session_closed", "Desktop connection changed; reconnect explicitly"))
                                    } else if matches!(request.command, Command::ControlStatus {}) {
                                        Ok(None)
                                    } else {
                                        lease.try_acquire_owned().map(Some).map_err(|_| Failure::new("busy", "Another local controller is using this session"))
                                    };
                                    Some(match permit {
                                        Ok(_permit) => {
                                            let mut byte = [0];
                                            tokio::select!{biased;
                                                _=socket.read(&mut byte)=>return Ok::<(),anyhow::Error>(()),
                                                response=removent_net::automation::call(&conn,&request)=>response?,
                                            }
                                        }
                                        Err(error) => Response { version: VERSION, operation_id:request.operation_id, result:Err(error) },
                                    })
                                }else{None};
                                write(&mut socket,&Reply{info,response,preview:false},MAX_RESPONSE_BYTES+1024).await
                            };
                            let _=tokio::time::timeout(Duration::from_secs(35),work).await;
                        });
                    }
                }
            }
        });
        Ok(Self { task })
    }
}
#[derive(Clone)]
pub struct Attachment {
    address: Address,
    pub info: Info,
}
impl Attachment {
    pub async fn find(paths: &DataPaths, host: [u8; 32]) -> anyhow::Result<Option<Self>> {
        let address = Address::new(paths, host)?;
        let mut socket =
            match tokio::time::timeout(Duration::from_secs(2), address.connect()).await? {
                Ok(s) => s,
                Err(e) if missing_broker(&e) => return Ok(None),
                Err(e) => return Err(e.into()),
            };
        let reply = tokio::time::timeout(Duration::from_secs(2), async {
            write(
                &mut socket,
                &Call {
                    generation: None,
                    request: None,
                    preview: false,
                },
                1024,
            )
            .await?;
            read::<Reply>(&mut socket, 4096).await
        })
        .await??;
        ensure!(
            reply.info.fingerprint == hex::encode(host),
            "Automation broker identity mismatch"
        );
        Ok(Some(Self {
            address,
            info: reply.info,
        }))
    }
    pub async fn alive(&self) -> bool {
        self.check_alive().await.unwrap_or(false)
    }

    /// A missing or replaced owner is terminal. A busy broker can time out
    /// without ending the RVP session.
    pub(super) async fn check_alive(&self) -> anyhow::Result<bool> {
        let probe = async {
            let mut socket = match self.address.connect().await {
                Ok(socket) => socket,
                Err(error) if missing_broker(&error) => return Ok(false),
                Err(error) => return Err(error.into()),
            };
            write(
                &mut socket,
                &Call {
                    generation: None,
                    request: None,
                    preview: false,
                },
                1024,
            )
            .await?;
            let reply: Reply = read(&mut socket, 4096).await?;
            Ok::<bool, anyhow::Error>(
                reply.info.generation == self.info.generation
                    && reply.info.fingerprint == self.info.fingerprint,
            )
        };
        tokio::time::timeout(Duration::from_secs(2), probe).await?
    }
    pub async fn call(&self, request: &Request) -> anyhow::Result<Response> {
        let mut socket = match self.address.connect().await {
            Ok(socket) => socket,
            Err(error) if missing_broker(&error) => {
                return Ok(Response {
                    version: VERSION,
                    operation_id: request.operation_id.clone(),
                    result: Err(Failure::new(
                        "session_closed",
                        "Desktop connection ended; reconnect explicitly",
                    )),
                });
            }
            Err(error) => return Err(error.into()),
        };
        write(
            &mut socket,
            &Call {
                generation: Some(self.info.generation.clone()),
                request: Some(request.clone()),
                preview: false,
            },
            MAX_REQUEST_BYTES + 1024,
        )
        .await?;
        let reply: Reply = read(&mut socket, MAX_RESPONSE_BYTES + 1024).await?;
        ensure!(
            reply.info.fingerprint == self.info.fingerprint,
            "Automation broker identity mismatch"
        );
        let response = reply.response.context("Missing automation response")?;
        ensure!(
            response.version == VERSION && response.operation_id == request.operation_id,
            "Automation response mismatch"
        );
        ensure!(
            reply.info.generation == self.info.generation
                || matches!(&response.result, Err(error) if error.code == "session_closed"),
            "Desktop session changed"
        );
        Ok(response)
    }

    pub async fn subscribe_preview(&self) -> anyhow::Result<Preview> {
        tokio::time::timeout(Duration::from_secs(3), async {
            let mut socket = self.address.connect().await?;
            write(
                &mut socket,
                &Call {
                    generation: Some(self.info.generation.clone()),
                    request: None,
                    preview: true,
                },
                1024,
            )
            .await?;
            let reply: Reply = read(&mut socket, 4096).await?;
            ensure!(
                reply.info.generation == self.info.generation
                    && reply.info.fingerprint == self.info.fingerprint,
                "Desktop session changed"
            );
            ensure!(reply.preview, "Remote desktop preview is unavailable");
            Ok(Preview(socket))
        })
        .await?
    }
}
async fn read<T: DeserializeOwned>(
    socket: &mut (impl AsyncRead + Unpin),
    limit: usize,
) -> anyhow::Result<T> {
    let len = socket.read_u32_le().await? as usize;
    ensure!(len <= limit, "Automation frame too large");
    let mut bytes = vec![0; len];
    socket.read_exact(&mut bytes).await?;
    serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("Invalid automation frame"))
}
async fn write<T: Serialize>(
    socket: &mut (impl AsyncWrite + Unpin),
    value: &T,
    limit: usize,
) -> anyhow::Result<()> {
    let bytes = serde_json::to_vec(value)?;
    ensure!(bytes.len() <= limit, "Automation frame too large");
    socket.write_u32_le(bytes.len() as u32).await?;
    socket.write_all(&bytes).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_unanswered_probe_does_not_confirm_the_owner_has_disconnected() {
        let directory = tempfile::tempdir().unwrap();
        let paths = DataPaths {
            root: directory.path().into(),
        };
        paths.ensure_layout().unwrap();
        let address = Address::new(&paths, [9; 32]).unwrap();
        let (mut listener, binding) = address.listen().await.unwrap();
        let attachment = Attachment {
            address,
            info: Info {
                generation: "current".into(),
                fingerprint: hex::encode([9; 32]),
                features: 0,
                preview_codec: None,
            },
        };
        let (probe, accepted) = tokio::join!(attachment.check_alive(), listener.accept());
        assert!(probe.unwrap_err().is::<tokio::time::error::Elapsed>());
        drop((accepted.unwrap(), listener, binding));
        assert!(!attachment.check_alive().await.unwrap());
    }
}
