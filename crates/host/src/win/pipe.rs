// SPDX-License-Identifier: Apache-2.0

//! A named pipe between two processes of this program. Every write arrives as one message.
//!
//! Reading and writing at the same time from two threads needs overlapped I/O: with the ordinary kind a waiting read would
//! block the writes.

use std::{
    io::{self, ErrorKind},
    os::windows::io::OwnedHandle,
    time::Duration,
};

use windows::{
    core::HSTRING,
    Win32::{
        Foundation::{
            ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, GENERIC_READ, GENERIC_WRITE,
            INVALID_HANDLE_VALUE,
        },
        Storage::FileSystem::{
            CreateFileW, ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED,
            FILE_SHARE_MODE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION,
            SECURITY_SQOS_PRESENT,
        },
        System::{
            Pipes::{
                ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId,
                SetNamedPipeHandleState, PIPE_READMODE_MESSAGE, PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_TYPE_MESSAGE,
            },
            IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
        },
    },
};

use super::{
    own, raw,
    security::SecurityDescriptor,
    sync::{wait_any, Event},
    wide,
};
use crate::{error::Context, Error, Result, NAME};

/// Longer than any message between our processes.
const MAX_MESSAGE: usize = 64 * 1024;
/// Small, so that a reader that hangs is noticed after about a second of pointer movement.
const BUFFER: u32 = 4096;

pub struct Pipe {
    handle: OwnedHandle,
}

impl Pipe {
    /// Creates the pipe for exactly one client. `rights` (SDDL) says who may connect.
    pub fn create(name: &str, rights: &str) -> Result<Self> {
        let descriptor = SecurityDescriptor::parse(rights)?;
        let attributes = descriptor.attributes();
        let path = pipe_path(name)?;
        // SAFETY: The path and the attributes are valid for the call.
        let handle = unsafe {
            CreateNamedPipeW(
                &path,
                // The first instance must be ours: otherwise somebody else made a pipe with this name before.
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED,
                PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                BUFFER,
                BUFFER,
                0,
                Some(&attributes),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error()).context("creating the pipe");
        }
        // SAFETY: The handle is new and nobody else has it.
        Ok(Self {
            handle: unsafe { own(handle) },
        })
    }

    /// Waits for the client. Gives up when `cancel` is signalled, for example because the client has ended.
    pub fn accept(&self, cancel: &OwnedHandle, timeout: Duration) -> Result<()> {
        self.transfer(cancel, timeout, |overlapped| {
            // SAFETY: `transfer` keeps the structure alive until the operation has ended.
            match unsafe { ConnectNamedPipe(raw(&self.handle), Some(overlapped)) } {
                // The client was faster. The event does not get signalled then, so there must be no waiting.
                Err(e) if e.code() == ERROR_PIPE_CONNECTED.to_hresult() => Started::Finished,
                other => other.into(),
            }
        })
        .context("waiting for the other process")?;
        Ok(())
    }

    /// The process at the other end of a pipe from [`Self::create`].
    pub fn client_process(&self) -> Result<u32> {
        let mut id = 0;
        // SAFETY: The handle is a connected pipe, `id` is for the result.
        unsafe { GetNamedPipeClientProcessId(raw(&self.handle), &mut id) }
            .context("identifying the other process")?;
        Ok(id)
    }

    pub fn connect(name: &str) -> Result<Self> {
        let path = pipe_path(name)?;
        // The other side may learn who we are, but not act as us.
        let flags = FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION;
        let access = GENERIC_READ.0 | GENERIC_WRITE.0;
        // SAFETY: The path is valid for the call.
        let handle = unsafe {
            CreateFileW(
                &path,
                access,
                FILE_SHARE_MODE(0),
                None,
                OPEN_EXISTING,
                flags,
                None,
            )
        }
        .context("connecting to the pipe")?;
        // SAFETY: The handle is new and nobody else has it.
        let handle = unsafe { own(handle) };
        // SAFETY: The handle is a pipe and the mode is valid for the call.
        unsafe { SetNamedPipeHandleState(raw(&handle), Some(&PIPE_READMODE_MESSAGE), None, None) }
            .context("setting up the pipe")?;
        Ok(Self { handle })
    }

    /// Waits for the next message. `cancel` ends the waiting with [`ErrorKind::Interrupted`].
    pub fn read(&self, cancel: &OwnedHandle) -> io::Result<Vec<u8>> {
        let mut buffer = vec![0; MAX_MESSAGE];
        let length = self.transfer(cancel, Duration::MAX, |overlapped| {
            // SAFETY: `transfer` returns only after the operation has ended, so buffer and structure live long enough.
            unsafe { ReadFile(raw(&self.handle), Some(&mut buffer), None, Some(overlapped)) }.into()
        })?;
        buffer.truncate(length);
        Ok(buffer)
    }

    /// Sends one message. Fails if the other side does not make room for it in time.
    pub fn write(&self, message: &[u8], cancel: &OwnedHandle, timeout: Duration) -> io::Result<()> {
        self.transfer(cancel, timeout, |overlapped| {
            // SAFETY: As in `read`.
            unsafe { WriteFile(raw(&self.handle), Some(message), None, Some(overlapped)) }.into()
        })?;
        Ok(())
    }

    /// Runs one overlapped operation and returns the number of bytes. In every case the operation has ended afterwards.
    fn transfer(
        &self,
        cancel: &OwnedHandle,
        timeout: Duration,
        start: impl FnOnce(*mut OVERLAPPED) -> Started,
    ) -> io::Result<usize> {
        let done = Event::new().map_err(io::Error::other)?;
        let mut overlapped = OVERLAPPED {
            hEvent: raw(done.handle()),
            ..Default::default()
        };
        let overlapped = std::ptr::from_mut(&mut overlapped);
        match start(overlapped) {
            Started::Finished => return Ok(0),
            Started::Failed(e) => return Err(e),
            Started::Pending => {}
        }
        let timeout = (timeout != Duration::MAX).then_some(timeout);
        let stopped = match wait_any(&[done.handle(), cancel], timeout) {
            Some(0) => None,
            Some(_) => Some(ErrorKind::Interrupted),
            None => Some(ErrorKind::TimedOut),
        };
        if stopped.is_some() {
            // SAFETY: Handle and structure are valid. Fails if the operation has ended in the meantime.
            let _ = unsafe { CancelIoEx(raw(&self.handle), Some(overlapped)) };
        }
        let mut bytes = 0;
        // SAFETY: As above. Waits until Windows does not use the structure and the buffer any more.
        let result =
            unsafe { GetOverlappedResult(raw(&self.handle), overlapped, &mut bytes, true) };
        match (result, stopped) {
            // It may have succeeded just before it was cancelled.
            (Ok(()), _) => Ok(bytes as usize),
            (Err(_), Some(reason)) => Err(reason.into()),
            (Err(e), None) => Err(e.into()),
        }
    }
}

enum Started {
    /// Nothing is running, the structure is not in use.
    Finished,
    Failed(io::Error),
    Pending,
}

impl From<windows::core::Result<()>> for Started {
    fn from(result: windows::core::Result<()>) -> Self {
        match result {
            // Success is also reported through the event.
            Ok(()) => Self::Pending,
            Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => Self::Pending,
            Err(e) => Self::Failed(e.into()),
        }
    }
}

fn pipe_path(name: &str) -> Result<HSTRING> {
    // Comes from the command line in the agent. It must not be able to name anything but a pipe of ours.
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::Other("not a name of a pipe".into()));
    }
    Ok(wide(format!(r"\\.\pipe\{NAME}-{name}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win::random_hex;

    /// The user who runs the tests.
    const OWNER: &str = "D:P(A;;GA;;;OW)(A;;GA;;;SY)";
    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn messages_in_both_directions_at_once() {
        let name = random_hex(16);
        let never = Event::new().unwrap();
        let server = Pipe::create(&name, OWNER).unwrap();
        assert!(Pipe::create(&name, OWNER).is_err(), "there can be only one");
        let client = Pipe::connect(&name).unwrap();
        server.accept(never.handle(), SECOND).unwrap();
        assert_eq!(server.client_process().unwrap(), std::process::id());
        std::thread::scope(|scope| {
            // Waits while the same handle is used for writing.
            let reader = scope.spawn(|| client.read(never.handle()).unwrap());
            std::thread::sleep(Duration::from_millis(50));
            client
                .write(b"from the client", never.handle(), SECOND)
                .unwrap();
            assert_eq!(server.read(never.handle()).unwrap(), b"from the client");
            server.write(b"one", never.handle(), SECOND).unwrap();
            server.write(b"two", never.handle(), SECOND).unwrap();
            assert_eq!(reader.join().unwrap(), b"one");
        });
        assert_eq!(client.read(never.handle()).unwrap(), b"two");
        drop(server);
        assert!(client.read(never.handle()).is_err());
    }

    #[test]
    fn waiting_can_be_cancelled() {
        let (cancel, never) = (Event::new().unwrap(), Event::new().unwrap());
        let name = random_hex(16);
        let server = Pipe::create(&name, OWNER).unwrap();
        assert!(server
            .accept(never.handle(), Duration::from_millis(20))
            .is_err());
        let client = Pipe::connect(&name).unwrap();
        server.accept(never.handle(), SECOND).unwrap();
        cancel.set();
        assert_eq!(
            client.read(cancel.handle()).unwrap_err().kind(),
            ErrorKind::Interrupted
        );
    }

    #[test]
    fn a_reader_that_hangs_is_noticed() {
        let never = Event::new().unwrap();
        let name = random_hex(16);
        let server = Pipe::create(&name, OWNER).unwrap();
        let _client = Pipe::connect(&name).unwrap();
        server.accept(never.handle(), SECOND).unwrap();
        let message = vec![0; 60_000];
        let error = server
            .write(&message, never.handle(), Duration::from_millis(50))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::TimedOut);
    }

    #[test]
    fn only_names_of_our_pipes() {
        for bad in ["", "..", r"..\other", "name", "12 34"] {
            assert!(pipe_path(bad).is_err());
        }
    }
}
