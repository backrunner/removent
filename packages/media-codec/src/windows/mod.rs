//! Low-latency synchronous, D3D11-aware Media Foundation transforms. COM,
//! MF and all device objects live on one MTA thread. The caller submits one
//! access unit at a time and never builds a second queue of compressed video.
mod d3d;
mod runtime;

use super::{DecodedBgra, VideoError};
use removent_proto::CodecId;
use std::{mem::ManuallyDrop, sync::mpsc};
use windows::{
    Win32::{Foundation::E_FAIL, Graphics::Direct3D11::*, Media::MediaFoundation::*},
    core::{Interface, Result},
};

// Single Annex B IDR generated locally with VideoToolbox via
// VideoEncoder::new(Hevc, 1920, 1080, 24000, 60), encoding one solid BGRA
// [32,80,192,255] frame at PTS 0. Enumeration alone can report a software
// transform or a decoder that buffers the only frame of an idle desktop.
pub(super) fn hevc_probe() -> bool {
    match Worker::start(CodecId::Hevc, 1920, 1080)
        .and_then(|worker| worker.decode(include_bytes!("probe.hevc"), 0))
    {
        Ok(frame) => matches!(
            frame.data.get(..4),
            Some([0..=80, 40..=125, 150..=230, 255])
        ),
        Err(e) => {
            tracing::debug!(%e,"HEVC hardware probe failed");
            false
        }
    }
}

struct Decoder {
    transform: IMFTransform,
    activation: IMFActivate,
    _manager: IMFDXGIDeviceManager,
    gpu: d3d::Processor,
    dimensions: (u32, u32),
    // Last field, dropped after every COM reference.
    runtime: runtime::Runtime,
}

fn set_output(transform: &IMFTransform, (w, h): (u32, u32)) -> Result<()> {
    // SAFETY: enumerate only the synchronous decoder's output stream zero.
    unsafe {
        for i in 0..32 {
            let ty = transform.GetOutputAvailableType(0, i)?;
            if ty.GetGUID(&MF_MT_SUBTYPE)? != MFVideoFormat_NV12 {
                continue;
            }
            let size = ty.GetUINT64(&MF_MT_FRAME_SIZE)?;
            let coded = ((size >> 32) as u32, size as u32);
            let mut aperture = [0u8; 16];
            let mut len = 0;
            let visible = if ty
                .GetBlob(
                    &MF_MT_MINIMUM_DISPLAY_APERTURE,
                    &mut aperture,
                    Some(&mut len),
                )
                .is_ok()
            {
                // MFVideoArea: two zero MFOffsets, followed by a signed SIZE.
                if len != 16 || aperture[..8] != [0; 8] {
                    return Err(MF_E_INVALIDMEDIATYPE.into());
                }
                (
                    u32::from_le_bytes(aperture[8..12].try_into().unwrap()),
                    u32::from_le_bytes(aperture[12..].try_into().unwrap()),
                )
            } else {
                coded
            };
            if visible != (w, h) || coded.0 < w || coded.1 < h {
                return Err(MF_E_INVALIDMEDIATYPE.into());
            }
            transform.SetOutputType(0, &ty, 0)?;
            return Ok(());
        }
    }
    Err(MF_E_INVALIDMEDIATYPE.into())
}

impl Decoder {
    fn new(codec: CodecId, w: u32, h: u32) -> Result<Self> {
        if w.min(h) < 2 || w.max(h) > 3840 || w.min(h) > 2160 || (w | h) & 1 != 0 {
            return Err(MF_E_INVALIDMEDIATYPE.into());
        }
        let runtime = runtime::Runtime::start()?;
        let subtype = if codec == CodecId::Hevc {
            MFVideoFormat_HEVC
        } else {
            MFVideoFormat_H264
        };
        let gpu = d3d::Processor::new(codec, w, h)?;
        let manager = runtime.device_manager(&gpu.device)?;
        let input = runtime.input_type(subtype, w, h)?;
        for activation in runtime.decoders(subtype)? {
            // SAFETY: all objects share this MTA. The device manager is kept
            // alive throughout streaming and detached before shutdown.
            unsafe {
                let Ok(transform) = activation.ActivateObject::<IMFTransform>() else {
                    continue;
                };
                let setup = || -> Result<()> {
                    let attr = transform.GetAttributes()?;
                    if attr.GetUINT32(&MF_SA_D3D11_AWARE)? == 0 {
                        return Err(E_FAIL.into());
                    }
                    attr.SetUINT32(&MF_LOW_LATENCY, 1)?;
                    transform
                        .ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)?;
                    transform.SetInputType(0, &input, 0)?;
                    set_output(&transform, (w, h))?;
                    transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
                    transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
                    Ok(())
                };
                match setup() {
                    Ok(()) => {
                        return Ok(Self {
                            transform,
                            activation,
                            _manager: manager,
                            gpu,
                            dimensions: (w, h),
                            runtime,
                        });
                    }
                    Err(error) => {
                        tracing::debug!(%error,?codec,"D3D11 decoder setup failed");
                        let _ = activation.ShutdownObject();
                    }
                }
            }
        }
        Err(MF_E_INVALIDMEDIATYPE.into())
    }

    fn decode(&self, data: &[u8], pts: i64) -> Result<DecodedBgra> {
        let sample = self.runtime.packet(data, pts)?;
        // SAFETY: ProcessOutput returns owned IMFSample and IMFCollection
        // references. Take both even on a format change or failed HRESULT.
        unsafe {
            self.transform.ProcessInput(0, &sample, 0)?;
            for _ in 0..3 {
                let mut output = MFT_OUTPUT_DATA_BUFFER::default();
                let result =
                    self.transform
                        .ProcessOutput(0, std::slice::from_mut(&mut output), &mut 0);
                let frame = ManuallyDrop::take(&mut output.pSample);
                drop(ManuallyDrop::take(&mut output.pEvents));
                if result
                    .as_ref()
                    .is_err_and(|e| e.code() == MF_E_TRANSFORM_STREAM_CHANGE)
                {
                    set_output(&self.transform, self.dimensions)?;
                    continue;
                }
                // No delayed pictures: an idle remote desktop may send only
                // one IDR. Buffered or CPU-only transforms must use fallback.
                result?;
                let frame = frame.ok_or(E_FAIL)?;
                let data = self.gpu.convert(&frame)?;
                return Ok(DecodedBgra {
                    surface: None,
                    data,
                    pts_us: pts,
                });
            }
        }
        Err(E_FAIL.into())
    }
}
impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: the decoder and device manager remain alive in this MTA.
        unsafe {
            let _ = self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            let _ = self
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            let _ = self
                .transform
                .ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, 0);
            let _ = self.activation.ShutdownObject();
        }
    }
}

type Reply = std::result::Result<DecodedBgra, VideoError>;
struct Job {
    data: Vec<u8>,
    pts: i64,
    reply: mpsc::SyncSender<Reply>,
}
pub(super) struct Worker(mpsc::SyncSender<Job>);

impl Worker {
    pub fn start(
        codec: CodecId,
        width: usize,
        height: usize,
    ) -> std::result::Result<Self, VideoError> {
        let (tx, rx) = mpsc::sync_channel::<Job>(1);
        let (ready, started) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("video-dxva".into())
            .spawn(move || {
                let decoder = match Decoder::new(codec, width as u32, height as u32) {
                    Ok(decoder) => decoder,
                    Err(e) => {
                        let _ = ready.send(Err(VideoError::Gpu(e.to_string())));
                        return;
                    }
                };
                if ready.send(Ok(())).is_err() {
                    return;
                }
                while let Ok(job) = rx.recv() {
                    let result = decoder
                        .decode(&job.data, job.pts)
                        .map_err(|e| VideoError::Gpu(e.to_string()));
                    let _ = job.reply.send(result);
                }
            })
            .map_err(|e| VideoError::Gpu(e.to_string()))?;
        started
            .recv_timeout(std::time::Duration::from_secs(3))
            .map_err(|_| VideoError::Unsupported)??;
        Ok(Self(tx))
    }
    pub fn decode(&self, data: &[u8], pts: i64) -> Reply {
        let (reply, rx) = mpsc::sync_channel(1);
        self.0
            .try_send(Job {
                data: data.to_vec(),
                pts,
                reply,
            })
            .map_err(|_| VideoError::Unsupported)?;
        rx.recv_timeout(std::time::Duration::from_secs(2))
            .map_err(|_| VideoError::Unsupported)?
    }
}
