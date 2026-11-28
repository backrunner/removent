//! Same-user, read-only frame subscription. One latest frame per session.
use super::transport::{Client, Server};
use crate::DecodedFrame;
use anyhow::ensure;
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::watch,
};

const MAX_BYTES: usize = 32 * 1024 * 1024;

pub(super) struct Source {
    pub(super) codec: String,
    pub(super) frames: removent_core::latest::Receiver<DecodedFrame>,
}

pub struct Preview(pub(super) Client);

fn frame_bytes(width: u32, height: u32) -> Option<usize> {
    let len = usize::try_from(u64::from(width) * u64::from(height))
        .ok()?
        .checked_mul(4)?;
    (len > 0 && len <= MAX_BYTES).then_some(len)
}

pub(super) fn valid(frame: &DecodedFrame) -> bool {
    frame.surface.is_none() && frame_bytes(frame.width, frame.height) == Some(frame.data.len())
}

pub(super) async fn serve(
    socket: Server,
    mut frames: watch::Receiver<Option<Arc<DecodedFrame>>>,
) -> anyhow::Result<()> {
    let (mut read, mut write) = tokio::io::split(socket);
    let stream = async {
        loop {
            let frame = frames.borrow_and_update().clone();
            if let Some(frame) = frame {
                tokio::time::timeout(Duration::from_secs(3), async {
                    write.write_u32_le(frame.width).await?;
                    write.write_u32_le(frame.height).await?;
                    write.write_i64_le(frame.pts_us).await?;
                    write.write_all(&frame.data).await
                })
                .await??;
                tokio::time::sleep(Duration::from_millis(33)).await;
            }
            if frames.changed().await.is_err() {
                return Ok(());
            }
        }
    };
    let mut input = [0];
    tokio::select! {
        _ = read.read(&mut input) => Ok(()),
        result = stream => result,
    }
}

impl Preview {
    pub async fn next_frame(&mut self) -> anyhow::Result<Option<DecodedFrame>> {
        let mut width = [0; 4];
        match self.0.read(&mut width[..1]).await {
            Ok(0) => return Ok(None),
            Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => return Ok(None),
            result => {
                result?;
            }
        }
        self.0.read_exact(&mut width[1..]).await?;
        let width = u32::from_le_bytes(width);
        let height = self.0.read_u32_le().await?;
        let pts_us = self.0.read_i64_le().await?;
        let len = frame_bytes(width, height)
            .ok_or_else(|| anyhow::anyhow!("Invalid preview dimensions"))?;
        let mut data = vec![0; len];
        let received = self.0.read_exact(&mut data).await?;
        ensure!(received == len, "Incomplete preview frame");
        Ok(Some(DecodedFrame {
            surface: None,
            data,
            width,
            height,
            pts_us,
        }))
    }
}
