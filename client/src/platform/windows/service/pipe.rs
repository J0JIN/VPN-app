//! 화면이 붙는 이름 있는 파이프. 연결 하나에 요청 하나를 받고 응답 하나를 보낸다.
//! 인스턴스는 처음에 모두 만들고 다시 쓴다. 이름이 비는 순간이 없어 다른 프로그램이 같은 이름을 차지하지 못한다.

use crate::net::wide;
use std::io::{Error, ErrorKind, Result};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::time::{Duration, Instant};
use windows_sys::core::BOOL;
use windows_sys::Win32::Foundation::{
    ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::{
    ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject, INFINITE};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

pub const NAME: &str = r"\\.\pipe\HomeVPN";
/// 해제 하나가 오래 걸려도 다른 연결의 상태 조회에 답할 만큼만 둔다.
const INSTANCES: u32 = 4;
const MAX_REQUEST: usize = 4096;
/// 상대가 요청을 보내지 않거나 응답을 읽지 않을 때 인스턴스를 되찾는 시간.
const CLIENT_TIMEOUT: Duration = Duration::from_secs(5);

pub struct Instance {
    pipe: OwnedHandle,
    event: OwnedHandle,
}

/// 같은 이름의 파이프가 이미 있으면 실패한다.
pub fn create(name: &str, security: &SECURITY_ATTRIBUTES) -> Result<Vec<Instance>> {
    (0..INSTANCES)
        .map(|index| {
            let first = if index == 0 {
                FILE_FLAG_FIRST_PIPE_INSTANCE
            } else {
                0
            };
            let pipe = unsafe {
                CreateNamedPipeW(
                    wide(name).as_ptr(),
                    PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | first,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                    INSTANCES,
                    MAX_REQUEST as u32,
                    MAX_REQUEST as u32,
                    0,
                    security,
                )
            };
            if pipe == INVALID_HANDLE_VALUE {
                return Err(Error::last_os_error());
            }
            let pipe = unsafe { OwnedHandle::from_raw_handle(pipe) };
            let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
            if event.is_null() {
                return Err(Error::last_os_error());
            }
            let event = unsafe { OwnedHandle::from_raw_handle(event) };
            Ok(Instance { pipe, event })
        })
        .collect()
}

impl Instance {
    /// 비동기로 시작한 입출력을 기다린다. 시간이 지나면 취소하고, 커널이 버퍼를 놓을 때까지 기다린 뒤 돌아온다.
    fn finish(
        &self,
        timeout: Option<Duration>,
        start: impl FnOnce(*mut OVERLAPPED) -> BOOL,
    ) -> Result<usize> {
        let mut overlapped = OVERLAPPED {
            hEvent: self.event.as_raw_handle(),
            ..Default::default()
        };
        let overlapped: *mut OVERLAPPED = &mut overlapped;
        if start(overlapped) == 0 {
            let error = Error::last_os_error();
            match error.raw_os_error().map(|code| code as u32) {
                Some(ERROR_IO_PENDING) => {}
                Some(ERROR_PIPE_CONNECTED) => return Ok(0),
                _ => return Err(error),
            }
        }
        let timeout = timeout.map_or(INFINITE, |timeout| timeout.as_millis() as u32);
        let mut bytes = 0;
        unsafe {
            if WaitForSingleObject(self.event.as_raw_handle(), timeout) != WAIT_OBJECT_0 {
                CancelIoEx(self.pipe.as_raw_handle(), overlapped);
            }
            if GetOverlappedResult(self.pipe.as_raw_handle(), overlapped, &mut bytes, 1) == 0 {
                return Err(Error::last_os_error());
            }
        }
        Ok(bytes as usize)
    }

    fn read(&self, buffer: &mut [u8], timeout: Duration) -> Result<usize> {
        self.finish(Some(timeout), |overlapped| unsafe {
            ReadFile(
                self.pipe.as_raw_handle(),
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                std::ptr::null_mut(),
                overlapped,
            )
        })
    }

    fn receive(&self) -> Result<Vec<u8>> {
        let deadline = Instant::now() + CLIENT_TIMEOUT;
        let mut request = Vec::new();
        let mut buffer = [0u8; 512];
        loop {
            let count = self.read(
                &mut buffer,
                deadline.saturating_duration_since(Instant::now()),
            )?;
            if count == 0 {
                return Err(ErrorKind::UnexpectedEof.into());
            }
            request.extend_from_slice(&buffer[..count]);
            if let Some(end) = request.iter().position(|byte| *byte == b'\n') {
                request.truncate(end);
                return Ok(request);
            }
            if request.len() > MAX_REQUEST {
                return Err(ErrorKind::InvalidData.into());
            }
        }
    }

    fn send(&self, response: &str) -> Result<()> {
        let deadline = Instant::now() + CLIENT_TIMEOUT;
        let line = format!("{response}\n");
        let mut rest = line.as_bytes();
        while !rest.is_empty() {
            let timeout = deadline.saturating_duration_since(Instant::now());
            let count = self.finish(Some(timeout), |overlapped| unsafe {
                WriteFile(
                    self.pipe.as_raw_handle(),
                    rest.as_ptr(),
                    rest.len() as u32,
                    std::ptr::null_mut(),
                    overlapped,
                )
            })?;
            rest = &rest[count..];
        }
        // 여기서 바로 끊으면 읽지 않은 응답이 사라진다. 상대가 닫을 때까지 기다린다.
        let _ = self.read(&mut [0], CLIENT_TIMEOUT);
        Ok(())
    }

    /// 연결 하나를 처리한다. 상대가 잘못한 것은 그 연결만 끊는다.
    pub fn serve(&self, answer: impl FnOnce(&[u8]) -> String) -> Result<()> {
        let result = self
            .finish(None, |overlapped| unsafe {
                ConnectNamedPipe(self.pipe.as_raw_handle(), overlapped)
            })
            .and_then(|_| self.receive())
            .and_then(|request| self.send(&answer(&request)));
        unsafe { DisconnectNamedPipe(self.pipe.as_raw_handle()) };
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::OpenOptions;
    use std::io::{Read, Write};
    use windows_sys::Win32::Foundation::ERROR_PIPE_BUSY;

    const EVERYONE: &str = "D:P(A;;GA;;;WD)";

    fn name(test: &str) -> String {
        format!(r"\\.\pipe\HomeVPN-test-{test}-{}", std::process::id())
    }

    fn ask(name: &str, request: &[u8]) -> Result<String> {
        // 서버가 다음 연결을 기다리기 전이면 모두 사용 중이다. 화면처럼 쉬고 다시 연다.
        let mut client = loop {
            match OpenOptions::new().read(true).write(true).open(name) {
                Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                    std::thread::sleep(Duration::from_millis(1));
                }
                opened => break opened?,
            }
        };
        client.write_all(request)?;
        let mut response = Vec::new();
        let mut byte = [0];
        while client.read(&mut byte)? == 1 && byte[0] != b'\n' {
            response.push(byte[0]);
        }
        Ok(String::from_utf8(response).unwrap())
    }

    #[test]
    fn answers_requests_one_after_another_on_the_same_instance() {
        let name = name("answer");
        let security = crate::net::security_attributes(EVERYONE).unwrap();
        let instances = create(&name, &security).unwrap();
        std::thread::scope(|scope| {
            for instance in &instances {
                scope.spawn(move || {
                    for _ in 0..2 {
                        instance
                            .serve(|request| String::from_utf8_lossy(request).to_uppercase())
                            .unwrap();
                    }
                });
            }
            for _ in 0..INSTANCES * 2 {
                assert_eq!(ask(&name, b"status\n").unwrap(), "STATUS");
            }
        });
    }

    #[test]
    fn drops_oversized_and_silent_clients() {
        let name = name("limit");
        let security = crate::net::security_attributes(EVERYONE).unwrap();
        let instance = create(&name, &security).unwrap().remove(0);
        std::thread::scope(|scope| {
            let server = scope.spawn(|| {
                let oversized = instance.serve(|_| unreachable!("끝나지 않은 요청"));
                let started = Instant::now();
                let silent = instance.serve(|_| unreachable!("보내지 않은 요청"));
                (oversized, silent, started.elapsed())
            });
            let open = || OpenOptions::new().read(true).write(true).open(&name);
            let mut client = open().unwrap();
            let _ = client.write_all(&[b'x'; MAX_REQUEST + 512]);
            // 서버가 끊은 뒤 같은 인스턴스에 다시 붙는다.
            let deadline = Instant::now() + CLIENT_TIMEOUT;
            let silent = loop {
                match open() {
                    Ok(client) => break client,
                    Err(error) if Instant::now() >= deadline => panic!("{error}"),
                    Err(_) => std::thread::sleep(Duration::from_millis(20)),
                }
            };
            let (oversized, timed_out, waited) = server.join().unwrap();
            drop(silent);
            assert_eq!(oversized.unwrap_err().kind(), ErrorKind::InvalidData);
            assert!(timed_out.is_err());
            assert!(waited < CLIENT_TIMEOUT * 2, "{waited:?}");
        });
    }

    #[test]
    fn refuses_a_name_that_already_exists() {
        let name = name("squat");
        let security = crate::net::security_attributes(EVERYONE).unwrap();
        let _taken = create(&name, &security).unwrap();
        assert!(create(&name, &security).is_err());
    }

    #[test]
    fn refuses_clients_outside_the_security_descriptor() {
        let name = name("denied");
        let security = crate::net::security_attributes("D:P(A;;GA;;;SY)").unwrap();
        // SYSTEM만 붙을 수 있다. 다음 인스턴스도 만들 수 없으므로 첫 인스턴스만 만들어진 채 실패할 수 있다.
        let instances = create(&name, &security);
        if instances.is_ok() {
            let error = OpenOptions::new()
                .read(true)
                .write(true)
                .open(&name)
                .unwrap_err();
            assert_eq!(error.kind(), ErrorKind::PermissionDenied);
        }
    }
}
