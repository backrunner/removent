//! Decode surfaces remain NV12 on the GPU through color conversion. GPUI's
//! portable RenderImage consumes tightly packed BGRA, so only the result is
//! read back, through one reusable staging texture.
use super::*;
use windows::Win32::{
    Foundation::{HMODULE, RECT},
    Graphics::{Direct3D::D3D_DRIVER_TYPE_HARDWARE, Dxgi::Common::*},
};

pub(super) struct Processor {
    pub device: ID3D11Device,
    device_video: ID3D11VideoDevice,
    context: ID3D11DeviceContext,
    video: ID3D11VideoContext,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    target: ID3D11Texture2D,
    view: ID3D11VideoProcessorOutputView,
    staging: ID3D11Texture2D,
    width: u32,
    height: u32,
}

impl Processor {
    pub fn new(codec: CodecId, w: u32, h: u32) -> Result<Self> {
        let profile = match codec {
            CodecId::Hevc => D3D11_DECODER_PROFILE_HEVC_VLD_MAIN,
            CodecId::H264 => D3D11_DECODER_PROFILE_H264_VLD_NOFGT,
            _ => return Err(E_FAIL.into()),
        };
        let mut device = None;
        let mut context = None;
        // SAFETY: request the hardware adapter, keep resources on this device,
        // and enable multithread protection for Media Foundation's DXVA calls.
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let device = device.ok_or(E_FAIL)?;
            let context = context.ok_or(E_FAIL)?;
            let _ = context
                .cast::<ID3D11Multithread>()?
                .SetMultithreadProtected(true);
            let device_video: ID3D11VideoDevice = device.cast()?;
            let video: ID3D11VideoContext = context.cast()?;
            let desc = D3D11_VIDEO_DECODER_DESC {
                Guid: profile,
                SampleWidth: w,
                SampleHeight: h,
                OutputFormat: DXGI_FORMAT_NV12,
            };
            if !device_video
                .CheckVideoDecoderFormat(&profile, DXGI_FORMAT_NV12)?
                .as_bool()
                || device_video.GetVideoDecoderConfigCount(&desc)? == 0
            {
                return Err(MF_E_INVALIDMEDIATYPE.into());
            }
            let rate = DXGI_RATIONAL {
                Numerator: 60,
                Denominator: 1,
            };
            let enumerator = device_video.CreateVideoProcessorEnumerator(
                &D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                    InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                    InputFrameRate: rate,
                    InputWidth: w,
                    InputHeight: h,
                    OutputFrameRate: rate,
                    OutputWidth: w,
                    OutputHeight: h,
                    Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
                },
            )?;
            let processor = device_video.CreateVideoProcessor(&enumerator, 0)?;
            let rect = RECT {
                left: 0,
                top: 0,
                right: w as i32,
                bottom: h as i32,
            };
            video.VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&rect));
            video.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&rect));
            video.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            video.VideoProcessorSetOutputAlphaFillMode(
                &processor,
                D3D11_VIDEO_PROCESSOR_ALPHA_FILL_MODE_OPAQUE,
                0,
            );
            let colors = video.cast::<ID3D11VideoContext1>()?;
            colors.VideoProcessorSetStreamColorSpace1(
                &processor,
                0,
                DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
            );
            colors.VideoProcessorSetOutputColorSpace1(
                &processor,
                DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
            );
            let mut desc = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                ..Default::default()
            };
            let mut target = None;
            device.CreateTexture2D(&desc, None, Some(&mut target))?;
            let target = target.ok_or(E_FAIL)?;
            let mut view = None;
            device_video.CreateVideoProcessorOutputView(
                &target,
                &enumerator,
                &D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                    ..Default::default()
                },
                Some(&mut view),
            )?;
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            let mut staging = None;
            device.CreateTexture2D(&desc, None, Some(&mut staging))?;
            Ok(Self {
                device,
                device_video,
                context,
                video,
                enumerator,
                processor,
                target,
                view: view.ok_or(E_FAIL)?,
                staging: staging.ok_or(E_FAIL)?,
                width: w,
                height: h,
            })
        }
    }

    pub fn convert(&self, sample: &IMFSample) -> Result<Vec<u8>> {
        // SAFETY: the sample owns the decoder surface. GetResource returns an
        // owned reference identified by the requested IID. All blit resources
        // are held until CopyResource and the synchronized staging map finish.
        unsafe {
            let buffer: IMFDXGIBuffer = sample.GetBufferByIndex(0)?.cast()?;
            let mut ptr = std::ptr::null_mut();
            buffer.GetResource(&ID3D11Texture2D::IID, &mut ptr)?;
            if ptr.is_null() {
                return Err(E_FAIL.into());
            }
            let texture = ID3D11Texture2D::from_raw(ptr);
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            texture.GetDesc(&mut desc);
            let slice = buffer.GetSubresourceIndex()?;
            // Decoders pad NV12 textures to macroblock boundaries. The source
            // rectangle is the validated display aperture, never the padding.
            if desc.Format != DXGI_FORMAT_NV12
                || desc.MipLevels != 1
                || slice >= desc.ArraySize
                || desc.Width < self.width
                || desc.Height < self.height
            {
                return Err(MF_E_INVALIDMEDIATYPE.into());
            }
            let input_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VPIV {
                        MipSlice: 0,
                        ArraySlice: slice,
                    },
                },
                ..Default::default()
            };
            let mut input = None;
            self.device_video.CreateVideoProcessorInputView(
                &texture,
                &self.enumerator,
                &input_desc,
                Some(&mut input),
            )?;
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(input),
                ..Default::default()
            };
            let blit = self.video.VideoProcessorBlt(
                &self.processor,
                &self.view,
                0,
                std::slice::from_ref(&stream),
            );
            ManuallyDrop::drop(&mut stream.pInputSurface);
            blit?;
            self.context.CopyResource(&self.staging, &self.target);
            let stride = self.width as usize * 4;
            let mut bytes = vec![0; stride * self.height as usize];
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            let valid = !map.pData.is_null() && map.RowPitch as usize >= stride;
            if valid {
                for (i, row) in bytes.chunks_exact_mut(stride).enumerate() {
                    let src = map.pData.cast::<u8>().add(i * map.RowPitch as usize);
                    std::ptr::copy_nonoverlapping(src, row.as_mut_ptr(), stride);
                }
            }
            self.context.Unmap(&self.staging, 0);
            if !valid {
                return Err(E_FAIL.into());
            }
            Ok(bytes)
        }
    }
}
