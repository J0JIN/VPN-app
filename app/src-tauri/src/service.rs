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
    /// 차단됨인데 서비스가 스스로 복구를 기다리는 구간이다(집 경로가 끊긴 직후). 서비스의 필드 이름은 정해지는 중이다.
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
    /// 다른 연결이나 해제를 처리하는 중이다. 다시 조회해 그 화면을 보이면 된다.
    Busy,
}

#[cfg(feature = "fake")]
pub use crate::fake::{connect, disconnect, exits, health, start, status};

// 파이프 연결은 서비스의 규격이 확정된 뒤에 넣는다. 그때까지 가짜 없이 빌드하면 "서비스가 설치되지 않았습니다"로만 보인다.
#[cfg(not(feature = "fake"))]
mod pending_pipe {
    use super::*;

    pub fn status() -> Result<Reply, Unreachable> {
        Err(Unreachable)
    }
    pub fn exits() -> Result<Exits, Unreachable> {
        Err(Unreachable)
    }
    pub fn connect(_exit: &str) -> Result<(), Refused> {
        Err(Refused::Unreachable)
    }
    /// seen은 화면이 본 상태다. 서비스는 지금 상태가 그것과 다르면 해제하지 않는다.
    /// None은 꺼짐인데 차단이 남은 때의 해제다.
    pub fn disconnect(_seen: Option<ActiveState>) -> Result<(), Refused> {
        Err(Refused::Unreachable)
    }
    pub fn health() -> Health {
        Health::NotInstalled
    }
    pub fn start() -> Result<(), Refused> {
        Err(Refused::Unreachable)
    }
}
#[cfg(not(feature = "fake"))]
pub use pending_pipe::{connect, disconnect, exits, health, start, status};
