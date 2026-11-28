//! Per-data-directory named pipe with a protected owner-only DACL.
use std::{ffi::c_void, io, os::windows::io::AsRawHandle, time::Duration};
use tokio::net::windows::named_pipe::{
    ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions,
};
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_PIPE_BUSY, LocalFree};
use windows_sys::Win32::Security::{
    Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        GetSecurityInfo, SE_KERNEL_OBJECT,
    },
    GetTokenInformation, OWNER_SECURITY_INFORMATION, PSID, SECURITY_ATTRIBUTES, TOKEN_QUERY,
    TOKEN_USER, TokenUser,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
pub fn pipe_name(paths: &crate::DataPaths) -> String {
    use sha2::{Digest, Sha256};
    let root = paths
        .root
        .canonicalize()
        .unwrap_or_else(|_| paths.root.clone());
    format!(
        r"\\.\pipe\removent-{}",
        hex::encode(Sha256::digest(
            root.to_string_lossy().to_lowercase().as_bytes()
        ))
    )
}
pub fn server(paths: &crate::DataPaths, first: bool) -> io::Result<NamedPipeServer> {
    let sddl: Vec<u16> = "D:P(A;;GA;;;OW)\0".encode_utf16().collect();
    create_server(&pipe_name(paths), first, &sddl)
}

fn create_server(name: &str, first: bool, sddl: &[u16]) -> io::Result<NamedPipeServer> {
    let mut descriptor = std::ptr::null_mut();
    // The owner-rights SID grants access only to the pipe's owner. Remote clients
    // are rejected independently of the ACL. The descriptor is copied by CreateNamedPipe.
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            1,
            &mut descriptor,
            std::ptr::null_mut(),
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let mut attrs = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let result = ServerOptions::new()
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            .create_with_security_attributes_raw(
                name,
                (&mut attrs as *mut SECURITY_ATTRIBUTES).cast::<c_void>(),
            );
        LocalFree(descriptor);
        result
    }
}

/// Bidirectional local pipe whose server and clients must be the current Windows
/// user. An explicit TokenUser SID also works when the token's default owner is
/// a group, such as Administrators for certain elevated tokens.
#[derive(Clone)]
pub struct UserPipe {
    name: String,
    user_sid: String,
}

impl UserPipe {
    pub fn new(paths: &crate::DataPaths, suffix: &str) -> io::Result<Self> {
        Ok(Self {
            name: format!("{}-{suffix}", pipe_name(paths)),
            user_sid: current_user_sid()?,
        })
    }

    pub fn server(&self, first: bool) -> io::Result<NamedPipeServer> {
        let sid = &self.user_sid;
        let sddl: Vec<u16> = format!("O:{sid}D:P(A;;GA;;;{sid})\0")
            .encode_utf16()
            .collect();
        create_server(&self.name, first, &sddl)
    }

    pub async fn connect(&self) -> io::Result<NamedPipeClient> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        loop {
            // ClientOptions defaults to SECURITY_IDENTIFICATION, which prevents
            // an unverified server from impersonating this process.
            match ClientOptions::new().open(&self.name) {
                Ok(stream) => {
                    let mut owner = std::ptr::null_mut();
                    let mut descriptor = std::ptr::null_mut();
                    // SAFETY: the handle is live and both out pointers are writable.
                    let status = unsafe {
                        GetSecurityInfo(
                            stream.as_raw_handle(),
                            SE_KERNEL_OBJECT,
                            OWNER_SECURITY_INFORMATION,
                            &mut owner,
                            std::ptr::null_mut(),
                            std::ptr::null_mut(),
                            std::ptr::null_mut(),
                            &mut descriptor,
                        )
                    };
                    if status != 0 {
                        return Err(io::Error::from_raw_os_error(status as i32));
                    }
                    let sid = sid_string(owner);
                    // SAFETY: GetSecurityInfo allocated the descriptor on success.
                    unsafe { LocalFree(descriptor) };
                    if sid? != self.user_sid {
                        return Err(io::Error::new(
                            io::ErrorKind::PermissionDenied,
                            "Named pipe belongs to another Windows user",
                        ));
                    }
                    return Ok(stream);
                }
                Err(error)
                    if error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32)
                        && tokio::time::Instant::now() < deadline =>
                {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                Err(error) => return Err(error),
            }
        }
    }
}

fn current_user_sid() -> io::Result<String> {
    let mut token = std::ptr::null_mut();
    // SAFETY: OpenProcessToken returns a handle owned by this function.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut size = 0;
    // SAFETY: the first call queries the buffer size. The second receives an
    // aligned buffer holding both TOKEN_USER and the SID it points to.
    let sid = unsafe {
        GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut size);
        let mut buffer = vec![0usize; (size as usize).div_ceil(std::mem::size_of::<usize>())];
        if size == 0
            || GetTokenInformation(
                token,
                TokenUser,
                buffer.as_mut_ptr().cast(),
                size,
                &mut size,
            ) == 0
        {
            Err(io::Error::last_os_error())
        } else {
            sid_string((*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid)
        }
    };
    unsafe { CloseHandle(token) };
    sid
}

fn sid_string(sid: PSID) -> io::Result<String> {
    let mut text = std::ptr::null_mut();
    if sid.is_null() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Missing Windows SID",
        ));
    }
    // SAFETY: callers supply a SID owned by an open token buffer or descriptor.
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: Windows returns a locally allocated, NUL-terminated UTF-16 string.
    unsafe {
        let len = (0..).take_while(|&i| *text.add(i) != 0).count();
        let result = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        LocalFree(text.cast());
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn user_pipe_verifies_current_owner_and_transfers_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let paths = crate::DataPaths {
            root: dir.path().into(),
        };
        let pipe = UserPipe::new(&paths, "test").unwrap();
        let mut server = pipe.server(true).unwrap();
        let mut client = pipe.connect().await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), server.connect())
            .await
            .unwrap()
            .unwrap();
        client.write_u32_le(42).await.unwrap();
        assert_eq!(server.read_u32_le().await.unwrap(), 42);
        server.write_u32_le(71).await.unwrap();
        assert_eq!(client.read_u32_le().await.unwrap(), 71);
        drop(server);
        assert_eq!(client.read(&mut [0]).await.unwrap(), 0);
    }
}
