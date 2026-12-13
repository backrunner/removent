//! Optional system components. Importing mfplat.dll at process startup would
//! prevent even software sessions on Windows editions without Media Foundation.
use super::*;
use libloading::os::windows::{LOAD_LIBRARY_SEARCH_SYSTEM32, Library};
use windows::Win32::System::Com::{
    COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::core::{GUID, HRESULT};

type Startup = unsafe extern "system" fn(u32, u32) -> HRESULT;
type Shutdown = unsafe extern "system" fn() -> HRESULT;
type Manager = unsafe extern "system" fn(*mut u32, *mut Option<IMFDXGIDeviceManager>) -> HRESULT;
type Enumerate = unsafe extern "system" fn(
    GUID,
    MFT_ENUM_FLAG,
    *const MFT_REGISTER_TYPE_INFO,
    *const MFT_REGISTER_TYPE_INFO,
    *mut *mut Option<IMFActivate>,
    *mut u32,
) -> HRESULT;
type MediaType = unsafe extern "system" fn(*mut Option<IMFMediaType>) -> HRESULT;
type Sample = unsafe extern "system" fn(*mut Option<IMFSample>) -> HRESULT;
type Buffer = unsafe extern "system" fn(u32, *mut Option<IMFMediaBuffer>) -> HRESULT;

pub(super) struct Runtime {
    shutdown: Shutdown,
    enumerate: Enumerate,
    manager: Manager,
    media_type: MediaType,
    sample: Sample,
    buffer: Buffer,
    _library: Library,
}

impl Runtime {
    pub fn start() -> Result<Self> {
        // SAFETY: Resolve the documented Windows ABI only from System32.
        // The library outlives all function calls, including MFShutdown.
        unsafe {
            let lib = Library::load_with_flags("mfplat.dll", LOAD_LIBRARY_SEARCH_SYSTEM32)
                .map_err(|_| E_FAIL)?;
            let startup = *lib.get::<Startup>(b"MFStartup").map_err(|_| E_FAIL)?;
            let shutdown = *lib.get::<Shutdown>(b"MFShutdown").map_err(|_| E_FAIL)?;
            let enumerate = *lib.get::<Enumerate>(b"MFTEnumEx").map_err(|_| E_FAIL)?;
            let manager = *lib
                .get::<Manager>(b"MFCreateDXGIDeviceManager")
                .map_err(|_| E_FAIL)?;
            let media_type = *lib
                .get::<MediaType>(b"MFCreateMediaType")
                .map_err(|_| E_FAIL)?;
            let sample = *lib.get::<Sample>(b"MFCreateSample").map_err(|_| E_FAIL)?;
            let buffer = *lib
                .get::<Buffer>(b"MFCreateMemoryBuffer")
                .map_err(|_| E_FAIL)?;
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            if let Err(error) = startup(MF_VERSION, MFSTARTUP_LITE).ok() {
                CoUninitialize();
                return Err(error);
            }
            Ok(Self {
                shutdown,
                enumerate,
                manager,
                media_type,
                sample,
                buffer,
                _library: lib,
            })
        }
    }

    pub fn device_manager(&self, device: &ID3D11Device) -> Result<IMFDXGIDeviceManager> {
        let mut token = 0;
        let mut manager = None;
        // SAFETY: out parameters are initialized and point to live storage.
        unsafe {
            (self.manager)(&mut token, &mut manager).ok()?;
            let manager = manager.ok_or(E_FAIL)?;
            manager.ResetDevice(device, token)?;
            Ok(manager)
        }
    }

    pub fn decoders(&self, subtype: GUID) -> Result<Vec<IMFActivate>> {
        let input = MFT_REGISTER_TYPE_INFO {
            guidMajorType: MFMediaType_Video,
            guidSubtype: subtype,
        };
        let mut list = std::ptr::null_mut();
        let mut count = 0;
        // SAFETY: MFTEnumEx returns a task-allocated array of owned references.
        // Move each reference out before freeing the array, even on no match.
        unsafe {
            (self.enumerate)(
                MFT_CATEGORY_VIDEO_DECODER,
                MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_LOCALMFT | MFT_ENUM_FLAG_SORTANDFILTER,
                &input,
                std::ptr::null(),
                &mut list,
                &mut count,
            )
            .ok()?;
            if list.is_null() {
                return Err(E_FAIL.into());
            }
            let entries = std::slice::from_raw_parts_mut(list, count as usize);
            let result = entries.iter_mut().filter_map(Option::take).collect();
            CoTaskMemFree(Some(list.cast()));
            Ok(result)
        }
    }

    pub fn input_type(&self, subtype: GUID, width: u32, height: u32) -> Result<IMFMediaType> {
        let mut ty = None;
        // SAFETY: the media type and attribute keys are live COM objects/constants.
        unsafe {
            (self.media_type)(&mut ty).ok()?;
            let ty = ty.ok_or(E_FAIL)?;
            ty.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            ty.SetGUID(&MF_MT_SUBTYPE, &subtype)?;
            ty.SetUINT64(
                &MF_MT_FRAME_SIZE,
                (u64::from(width) << 32) | u64::from(height),
            )?;
            ty.SetUINT64(&MF_MT_FRAME_RATE, (60u64 << 32) | 1)?;
            ty.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1)?;
            ty.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            if subtype == MFVideoFormat_HEVC {
                ty.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH265VProfile_Main_420_8.0 as u32)?;
            }
            Ok(ty)
        }
    }

    pub fn packet(&self, data: &[u8], pts: i64) -> Result<IMFSample> {
        let size = u32::try_from(data.len()).map_err(|_| E_FAIL)?;
        let mut sample = None;
        let mut buffer = None;
        // SAFETY: the buffer was allocated for exactly size bytes and stays
        // locked only during the copy. AddBuffer retains its own reference.
        unsafe {
            (self.sample)(&mut sample).ok()?;
            (self.buffer)(size, &mut buffer).ok()?;
            let sample = sample.ok_or(E_FAIL)?;
            let buffer = buffer.ok_or(E_FAIL)?;
            let mut dst = std::ptr::null_mut();
            buffer.Lock(&mut dst, None, None)?;
            std::ptr::copy_nonoverlapping(data.as_ptr(), dst, data.len());
            buffer.Unlock()?;
            buffer.SetCurrentLength(size)?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(pts.saturating_mul(10))?;
            Ok(sample)
        }
    }
}
impl Drop for Runtime {
    fn drop(&mut self) {
        // SAFETY: balanced with successful startup on this same decoder thread.
        unsafe {
            let _ = (self.shutdown)();
            CoUninitialize();
        }
    }
}
