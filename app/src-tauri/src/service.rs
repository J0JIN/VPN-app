//! 서비스와 주고받는 값. 화면은 이 타입만 본다. 줄 형식을 읽어 이 타입으로 바꾸는 일은 통신 쪽이 한다.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Home,
    Cloud,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exit {
    pub name: String,
    /// 서비스가 알린 종류. 이 판이 모르는 종류면 None이고, 화면은 설정의 이름만 보인다.
    pub kind: Option<Kind>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveState {
    Connecting,
    Connected,
    Recovering,
    Blocked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Path {
    Direct,
    Relay,
}

/// 꺼짐이 아닌 상태. 출구 없이 이 상태를 알리는 응답은 형식 오류로 보고 통신 쪽에서 버린다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Active {
    pub exit: String,
    pub state: ActiveState,
    pub path: Option<Path>,
    pub killswitch_active: bool,
    /// 차단됨인데 서비스가 스스로 복구를 기다리는 구간이다(집 경로가 끊긴 직후).
    pub awaiting_recovery: bool,
    pub last_checked_unix: Option<u64>,
    pub error: Option<String>,
    pub relay_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    /// 꺼짐인데 차단이 남아 있을 수 있다(상태 파일만 지워진 경우).
    Off {
        killswitch_active: bool,
    },
    Active(Active),
    /// 차단됨인데 출구가 없다(상태 파일이 깨진 경우). 서비스도 어느 출구였는지 모른다.
    BlockedUnknown {
        killswitch_active: bool,
    },
    /// 서비스가 설정 파일을 읽지 못해 상태를 주지 못한다. 차단표와 연결 프로세스가 있는지만 안다.
    Unconfigured {
        /// 파일은 있는데 읽거나 해석하지 못했으면 서비스가 알린 문장.
        unreadable: Option<String>,
        killswitch_active: bool,
        /// 서비스가 확인하지 못하면 참으로 온다.
        connection_process: bool,
    },
    /// 서비스가 답했지만 상태를 주지 못했다(차단을 확인하지 못했거나 상태 조회가 실패함). 서비스의 문장.
    /// 서비스에 닿지 못한 것과 다르다. 이때의 해제는 서비스가 본 상태를 대조하지 않고 받는다.
    Unstated(String),
    /// 연결을 받았지만 차단이 걸렸는지 아직 확인하지 못했다(pending: connect). 짧다.
    Starting,
    /// 해제가 진행 중이다(pending: disconnect). 서비스는 상태 대신 이것만 준다.
    Pending,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Exits {
    List {
        exits: Vec<Exit>,
        /// 연결 하나가 끝나기까지의 최대 시간. "최대 N초"와 "끝나지 않음" 판정에 쓴다.
        connect_timeout_seconds: u64,
    },
    Missing,
    Unreadable(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Health {
    Stopped,
    /// 시작하는 중이거나 실행 중이다.
    Running,
    NotInstalled,
}

/// 서비스에 닿지 못했거나 응답을 읽지 못함.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unreachable;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// 명령을 보내지 못했다. 서비스는 받지 않았다.
    Unreachable,
    /// 명령을 보냈는데 답을 받지 못했다(기다리기를 그만뒀거나 답 없이 끊김). 서비스에서는 계속되고 있을 수 있다.
    Unknown,
    /// 서비스가 알린 문장.
    Failed(String),
    /// 설정을 이유로 거부했다(no_config).
    NoConfig(String),
    /// 화면이 본 상태가 서비스의 지금 상태와 달라 거부됐다. 서비스가 알린 문장.
    Stale(String),
    /// 서비스가 "사용 안 함"으로 설정돼 시작되지 않았다(Windows의 실패 번호 1058). Windows가 알린 문장.
    Disabled(String),
    /// 서비스가 WireGuard 드라이버를 안전하게 내릴 수 없어 멈췄다(driver_not_held). 서비스가 알린 문장.
    NotHeld(String),
    /// 서비스가 차단이 걸려 있는지 확인하지 못해 멈췄다(block_not_confirmed). 서비스가 알린 문장.
    NotConfirmed(String),
    /// 다른 연결이나 해제를 처리하는 중이다. 다시 조회해 그 화면을 보이면 된다.
    Busy,
}

#[cfg(feature = "fake")]
pub use crate::fake::{connect, disconnect, exits, health, start, status};

/// 서비스의 파이프로 주고받는다(서비스 파이프 규격). 연결 하나에 요청 한 줄, 응답 한 줄이다.
#[cfg(not(feature = "fake"))]
mod piped {
    use std::fs::{File, OpenOptions};
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::ptr::{null, null_mut};
    use std::sync::mpsc::channel;
    use std::sync::Arc;
    use std::thread::sleep;
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Foundation::{
        ERROR_SERVICE_ALREADY_RUNNING, ERROR_SERVICE_DISABLED, ERROR_SERVICE_DOES_NOT_EXIST,
    };
    use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
    use windows_sys::Win32::System::Services::{
        CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatusEx, StartServiceW,
        SC_HANDLE, SC_MANAGER_CONNECT, SC_STATUS_PROCESS_INFO, SERVICE_QUERY_STATUS,
        SERVICE_RUNNING, SERVICE_START, SERVICE_STATUS_PROCESS, SERVICE_STOPPED,
    };
    use windows_sys::Win32::System::IO::CancelIoEx;

    use super::*;
    use crate::pipe;

    /// 서비스 관리자에 등록된 이름(서비스 파이프 규격 4절).
    const SERVICE: &str = "HomeVPN";
    /// 파이프의 상대가 서비스가 아니면 이 간격으로 새로 열어 이 시간까지 다시 본다(서비스가 막 다시 뜬 순간일 수 있다).
    const SERVER_RETRY: Duration = Duration::from_secs(1);
    const SERVER_WAIT: Duration = Duration::from_secs(3);
    /// "서비스 시작" 뒤 실행 중이 되기를 기다리는 간격과 횟수(규격: 1초마다 10초까지).
    const START_POLL: Duration = Duration::from_secs(1);
    const START_POLLS: u32 = 10;
    const CANCEL_RETRY: Duration = Duration::from_millis(50);
    const CANCEL_TRIES: u32 = 5;

    const PIPE: &str = r"\\.\pipe\HomeVPN";
    /// 서비스가 동시에 받는 연결이 다 찼을 때의 오류 번호(ERROR_PIPE_BUSY). 규격대로 쉬었다 다시 연다.
    const PIPE_BUSY: i32 = 231;
    const BUSY_RETRY: Duration = Duration::from_millis(200);
    const QUERY_BUSY_WAIT: Duration = Duration::from_secs(2);
    const COMMAND_BUSY_WAIT: Duration = Duration::from_secs(6);
    /// 기다리는 시간. 서비스의 제한(조회 10초, 연결의 답 80초)보다 길다.
    /// 80초는 막힘에서 다시 연결할 때 차단을 다시 확인하는 서비스(WS-07)의 가장 긴 시간이고, 그 앞의 서비스는 60초다.
    /// 잰 값이 아니라 서비스 코드에서 센 값이다.
    const QUERY_WAIT: Duration = Duration::from_secs(12);
    const CONNECT_WAIT: Duration = Duration::from_secs(95);
    /// 응답은 보통 1KB 안팎이다. 이보다 길면 서비스가 아닌 것으로 보고 읽기를 그만둔다.
    const READ_LIMIT: u64 = 64 * 1024;

    enum Lost {
        /// 요청을 다 쓰지 못했다. 서비스는 명령을 받지 않았다.
        Unsent,
        /// 요청은 나갔는데 응답 줄을 받지 못했다.
        Unanswered,
    }

    /// 디버그 빌드에서 가짜 파이프에 붙일 때의 이름(tools/fake-pipe.mjs). 릴리스 빌드에는 이 길이 없다.
    #[cfg(feature = "dev-pipe")]
    pub fn dev_pipe() -> Option<String> {
        std::env::var("HOMEVPN_DEV_PIPE")
            .ok()
            .filter(|name| !name.is_empty())
            .map(|name| format!(r"\\.\pipe\{name}"))
    }

    fn pipe_name() -> String {
        #[cfg(feature = "dev-pipe")]
        if let Some(name) = dev_pipe() {
            return name;
        }
        PIPE.into()
    }

    fn last_error() -> u32 {
        std::io::Error::last_os_error()
            .raw_os_error()
            .map_or(0, |code| code as u32)
    }

    /// 서비스를 상태 읽기 권한으로(시작할 때만 시작 권한을 더해) 열어 쓴다. 그보다 넓은 권한은 청하지 않는다.
    /// 열지 못하면 Windows 오류 번호를 준다.
    fn with_service<T>(more_access: u32, run: impl FnOnce(SC_HANDLE) -> T) -> Result<T, u32> {
        let name: Vec<u16> = SERVICE.encode_utf16().chain([0]).collect();
        // SAFETY: 이름은 0으로 끝나고 호출 동안 살아 있다. 받은 핸들은 이 함수 안에서 닫는다.
        unsafe {
            let manager = OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT);
            if manager.is_null() {
                return Err(last_error());
            }
            let service = OpenServiceW(manager, name.as_ptr(), SERVICE_QUERY_STATUS | more_access);
            let result = if service.is_null() {
                Err(last_error())
            } else {
                let result = run(service);
                CloseServiceHandle(service);
                Ok(result)
            };
            CloseServiceHandle(manager);
            result
        }
    }

    fn query_service(service: SC_HANDLE) -> Option<SERVICE_STATUS_PROCESS> {
        let mut status = SERVICE_STATUS_PROCESS::default();
        let mut needed = 0;
        // SAFETY: 버퍼는 이 구조체 하나이고 크기를 그대로 준다.
        let read = unsafe {
            QueryServiceStatusEx(
                service,
                SC_STATUS_PROCESS_INFO,
                (&raw mut status).cast(),
                size_of::<SERVICE_STATUS_PROCESS>() as u32,
                &mut needed,
            )
        };
        (read != 0).then_some(status)
    }

    /// 파이프를 만든 프로세스가 서비스 관리자가 아는 HomeVPN 서비스의 프로세스인지.
    /// 같은 이름의 파이프를 다른 프로그램이 먼저 만들어 두고 서비스인 척하는 것을 거른다.
    fn served_by_service(opened: &File) -> bool {
        let mut server = 0;
        // SAFETY: 핸들은 opened가 살아 있는 동안 유효하다.
        let known = unsafe { GetNamedPipeServerProcessId(opened.as_raw_handle(), &mut server) };
        let service = with_service(0, query_service).ok().flatten();
        known != 0
            && server != 0
            && service.is_some_and(|service| {
                service.dwCurrentState == SERVICE_RUNNING && service.dwProcessId == server
            })
    }

    fn exchange(request: String, busy_wait: Duration, wait: Duration) -> Result<String, Lost> {
        let started = Instant::now();
        #[cfg(feature = "dev-pipe")]
        let verify = dev_pipe().is_none();
        #[cfg(not(feature = "dev-pipe"))]
        let verify = true;
        let opened = loop {
            // 서비스가 이 프로세스의 권한을 빌려 쓰지 못하게 연다(SECURITY_ANONYMOUS).
            let opening = OpenOptions::new()
                .read(true)
                .write(true)
                .security_qos_flags(0)
                .open(pipe_name());
            match opening {
                // 요청을 쓰기 전에 본다. 어긋난 동안에는 아무것도 보내지 않는다.
                Ok(opened) if verify && !served_by_service(&opened) => {
                    if started.elapsed() >= SERVER_WAIT {
                        return Err(Lost::Unsent);
                    }
                    drop(opened);
                    sleep(SERVER_RETRY);
                }
                Ok(opened) => break Arc::new(opened),
                Err(error)
                    if error.raw_os_error() == Some(PIPE_BUSY) && started.elapsed() < busy_wait =>
                {
                    sleep(BUSY_RETRY);
                }
                Err(_) => return Err(Lost::Unsent),
            }
        };
        let (sender, receiver) = channel();
        let used = opened.clone();
        std::thread::spawn(move || {
            let mut used: &File = &used;
            let answer = match used.write_all(format!("{request}\n").as_bytes()) {
                Err(_) => Err(Lost::Unsent),
                Ok(()) => {
                    let mut line = String::new();
                    let read = BufReader::new(used.take(READ_LIMIT)).read_line(&mut line);
                    match read {
                        Ok(_) if line.ends_with('\n') => Ok(line),
                        _ => Err(Lost::Unanswered),
                    }
                }
            };
            let _ = sender.send(answer);
        });
        receiver.recv_timeout(wait).unwrap_or_else(|_| {
            // 기다리기를 그만둔다. 읽는 스레드가 서비스의 자리 하나를 쥔 채 남지 않게 읽기를 끊는다.
            // 스레드가 쓰기와 읽기 사이에 있으면 끊을 것이 없으므로 끝난 것을 볼 때까지 몇 번 되풀이한다.
            for _ in 0..CANCEL_TRIES {
                // SAFETY: 핸들은 opened가 살아 있는 동안 유효하다.
                unsafe { CancelIoEx(opened.as_raw_handle(), null_mut()) };
                if receiver.recv_timeout(CANCEL_RETRY).is_ok() {
                    break;
                }
            }
            Err(Lost::Unanswered)
        })
    }

    fn query(request: String) -> Result<String, Unreachable> {
        exchange(request, QUERY_BUSY_WAIT, QUERY_WAIT).map_err(|_| Unreachable)
    }

    fn command(request: String, wait: Duration) -> Result<(), Refused> {
        match exchange(request, COMMAND_BUSY_WAIT, wait) {
            Ok(line) => pipe::read_command(&line),
            Err(Lost::Unsent) => Err(Refused::Unreachable),
            Err(Lost::Unanswered) => Err(Refused::Unknown),
        }
    }

    pub fn status() -> Result<Reply, Unreachable> {
        pipe::read_status(&query(pipe::status_request())?)
    }

    pub fn exits() -> Result<Exits, Unreachable> {
        pipe::read_exits(&query(pipe::exits_request())?)
    }

    pub fn connect(exit: &str) -> Result<(), Refused> {
        command(pipe::connect_request(exit), CONNECT_WAIT)
    }

    /// seen은 화면이 본 상태다. 서비스는 지금 상태가 그것과 다르면 해제하지 않는다.
    /// None은 꺼짐인데 차단이 남은 때의 해제다. wait를 넘기면 답을 기다리기를 그만둔다(해제는 서비스에서 계속된다).
    pub fn disconnect(seen: Option<ActiveState>, wait: Duration) -> Result<(), Refused> {
        command(pipe::disconnect_request(seen), wait)
    }

    pub fn health() -> Health {
        match with_service(0, query_service) {
            Err(ERROR_SERVICE_DOES_NOT_EXIST) => Health::NotInstalled,
            Ok(Some(status)) if status.dwCurrentState == SERVICE_STOPPED => Health::Stopped,
            // 상태를 읽지 못했으면 멈췄다고 단정하지 않는다("서비스 시작"을 권하지 않는다).
            _ => Health::Running,
        }
    }

    /// 실패했을 때 얻을 수 있는 것은 Windows의 오류 번호와 그 문장뿐이다. 서비스는 이유를 따로 남기지 않는다.
    pub fn start() -> Result<(), Refused> {
        let asked = with_service(SERVICE_START, |service| {
            // SAFETY: 핸들은 with_service가 닫기 전까지 유효하다. 넘기는 인자는 없다.
            if unsafe { StartServiceW(service, 0, null()) } == 0 {
                Err(last_error())
            } else {
                Ok(())
            }
        });
        match asked {
            Ok(Ok(()) | Err(ERROR_SERVICE_ALREADY_RUNNING)) => {}
            Ok(Err(code)) | Err(code) => {
                let sentence = std::io::Error::from_raw_os_error(code as i32).to_string();
                return Err(if code == ERROR_SERVICE_DISABLED {
                    Refused::Disabled(sentence)
                } else {
                    Refused::Failed(sentence)
                });
            }
        }
        // 서비스는 파이프를 만든 뒤에 실행 중을 알린다.
        for _ in 0..START_POLLS {
            sleep(START_POLL);
            let running = with_service(0, query_service)
                .ok()
                .flatten()
                .is_some_and(|status| status.dwCurrentState == SERVICE_RUNNING);
            if running {
                return Ok(());
            }
        }
        // 요청은 받아들여졌는데 아직 실행 중이 아니다.
        Err(Refused::Unknown)
    }
}
#[cfg(all(not(feature = "fake"), feature = "dev-pipe"))]
pub use piped::dev_pipe;
#[cfg(not(feature = "fake"))]
pub use piped::{connect, disconnect, exits, health, start, status};
