//! 서비스가 알린 것과 앱이 기억하는 것을 화면 값으로 바꾼다.
//! 화면에 나오는 문구와 "막힘" 판정은 이 파일에만 둔다. 화면 쪽(ui/main.ts)은 받은 값을 그리기만 한다.

use serde::Serialize;

use crate::memory::{Failure, FailureKind, Lost, Memory, Stopped, Unresolved};
use crate::service::{Active, ActiveState, Kind, Path};

/// 서비스가 답하지 않을 때의 네 모습.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    /// 멈춤인지 응답 없음인지 아직 판정하지 않았다.
    Checking,
    Stopped,
    NotInstalled,
    Hung,
}

/// 꺼짐에서 읽은 설정 파일의 상태.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Config {
    Listed,
    Missing,
    Unreadable,
}

/// 막혀 있고 출구를 모를 때 VPN이 어떤지.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Vpn {
    /// 서비스는 꺼짐이라고 한다(상태 파일만 지워진 경우. 명세 15.9절).
    Off,
    /// 차단됨인데 출구가 없다(상태 파일이 깨진 경우. 명세 15.13절).
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Observed {
    NoConfig {
        unreadable: Option<String>,
    },
    Off,
    /// 막혀 있는데 서비스가 출구를 모른다.
    OffBlocked(Config, Vpn),
    Active(Active),
    /// 차단됨인데 출구를 모르고 차단도 없다. 보호되지 않음으로 그린다(명세 15.13절).
    Exposed,
    /// 서비스가 답했지만 상태를 주지 못했다(명세 15.16절). 서비스의 문장.
    Unstated(String),
    /// 서비스가 설정 파일을 읽지 못하는데 연결 프로세스가 있다. 상태와 출구는 모른다(명세 15.15절).
    Unconfigured {
        unreadable: Option<String>,
        killswitch_active: bool,
    },
    Pending,
    Unreachable(Reach),
}

/// 서비스가 연결을 막 받은 동안 꺼짐 화면의 띠. "사용 가능"도 "막힘"도 아니다(명세 15.10절의 4).
const STARTING_BAND: &str = "연결을 시작하는 중 · 곧 인터넷을 막습니다";

// 연결 중의 문구. 연결 중에 터널로 트래픽이 나가는 것이 실측돼 바뀔 예정이다(사용자 결정 대기).
// 바뀌면 이 둘과 CONNECTING_BLOCKS만 고친다.
const CONNECTING_BAND: &str = "인터넷 막힘 · 확인이 끝나면 열립니다";
/// 연결 중을 "인터넷이 막힌 상태"로 셀지.
const CONNECTING_BLOCKS: bool = true;

// 취소와 해제는 누른 때부터 연결 제한 시간 + 이 여유를 넘기면 "끝나지 않음"으로 보인다.
// 서비스가 해제에 답하기까지의 가장 긴 시간(제한 시간 + 73초: 드라이버를 늦게 쥐어 성공하는 해제)에
// 답 뒤의 조회 한 번(11초까지), 조회 간격 1초, 파이프가 바쁠 때 여는 데 쓰는 6초, 여유 4초를 더했다. 실패의 답이 와도 그 조회가 답할 때까지
// 화면은 "해제하는 중"이다. 답보다 먼저 "끝나지 않음"을 말하지 않으려는 값이고, 늦게 아는 것은 받아들인다.
// 73초와 11초는 잰 값이 아니라 서비스 코드에서 센 값이다(시간 제한이 없는 호출은 0으로 셌다).
// 여유 4초는 서비스 쪽 셈의 작은 변화를 받아내려는 것이다.
const LATE_MARGIN_SECONDS: u64 = 95;
/// 서비스에게서 연결 제한 시간을 받지 못했을 때 쓰는 값. 출구 목록을 받지 못한 때(설정을 읽지 못하거나,
/// 서비스가 상태를 주지 못하는 화면만 본 때)에 쓰인다.
/// 서비스가 연결의 답을 주기까지의 가장 긴 시간(80초)보다 10초 길게 둔다.
const UNKNOWN_CONNECT_TIMEOUT_SECONDS: u64 = 90;
/// Windows 방화벽 알림 안내 둘. 서비스로 연결할 때 그 알림이 뜨는지 확인되지 않았다. 뜨지 않으면 끈다.
const SHOW_FIREWALL_NOTES: bool = true;
/// 취소·해제를 누르면 서비스가 알리기 전에도 곧바로 "하는 중"을 보일지(누른 뒤 "보호 중", "막힘"을 말하지 않게).
/// 끄면 연결 계열처럼 누른 버튼의 진행 표시만 한다. 정해지는 중이다(명세 15.4절).
const RELEASE_SHOWS_LEAVING_AT_ONCE: bool = true;

/// 서비스가 연결을 시작하는 중(pending: connect)이 이만큼 이어지면 취소 버튼을 보인다(명세 15.10절의 4).
/// 평소의 몇 초 동안 떴다가 연결 중 화면의 같은 버튼으로 바뀌는 것을 피한다.
const START_CANCEL_AFTER_SECONDS: u64 = 10;
/// "해제하는 중"이 이만큼 이어지면 "곧 끝납니다"라고 말하지 않는다. 늦은 취소 버튼과 같은 값이다.
const LEAVING_LONG_AFTER_SECONDS: u64 = 10;
// "자세히"를 펼치면 나오는 번호 항목. 지금 RELEASE를 누르라는 항목과 "같은 버튼"은 그 화면에 그 버튼이 있을 때만 쓴다.
const RETRY_BELOW: &str = "잠시 뒤 \"보호 없이 인터넷 쓰기…\"를 누르세요.";
const RETRY: &str = "잠시 뒤 다시 해 보세요.";
const RETRY_BELOW_SOON: &str = "조금 뒤 \"보호 없이 인터넷 쓰기…\"를 누르세요.";
const RELEASE_SOON: &str = "조금 뒤 다시 해제하세요.";
const CANCEL_SOON: &str = "조금 뒤 다시 취소하세요.";
// 다시 시작하면 상자가 사라져 다음 번호를 볼 수 없다. 다시 시작과 그 뒤에 누를 것은 한 번호에 둔다.
// "같은 버튼"은 다시 켠 뒤에도 그 버튼이 있을 막힌 화면에서만 쓴다.
const RESTART_SAME: &str = "PC를 다시 시작한 뒤 같은 버튼을 누르세요.";
const RESTART_IF_BLOCKED: &str =
    "인터넷이 막힌 채 풀리지 않으면 PC를 다시 시작한 뒤 \"보호 없이 인터넷 쓰기…\"를 누르세요.";
const RESTART_AND_RELEASE: &str =
    "PC를 다시 시작하세요. 켜진 뒤에도 막혀 있으면 \"보호 없이 인터넷 쓰기…\"를 누르세요.";
const RESTART: &str = "PC를 다시 시작하세요.";
// 드라이버를 안전하게 내릴 수 없는 상태에서는 손 복구가 안전하지 않다. 늘 다시 시작 뒤에 둔다.
const BY_HAND: &str = "그래도 안 되면 사용 설명서의 손 복구 절차를 따르세요.";
const NOT_HELD_BELOW: &str = "\"보호 없이 인터넷 쓰기…\"를 누르세요.";
const NOT_HELD_RESTART_SAME: &str = "PC를 다시 시작한 뒤 같은 버튼으로 푸세요.";
const NOT_HELD_AGAIN: &str = "다시 해 보세요.";
const NOT_HELD_RESTART: &str =
    "PC를 다시 시작하세요. 켜진 뒤 막혀 있으면 \"보호 없이 인터넷 쓰기…\"로 푸세요.";
const NOT_HELD_CONNECT: &str = "다시 연결하세요.";
const NOT_HELD_RESTART_CONNECT: &str = "PC를 다시 시작한 뒤 다시 연결하세요.";
const NOT_CONFIRMED_RESTART: &str =
    "PC를 다시 시작하세요. 켜지면 인터넷이 VPN 없이 열릴 수 있습니다.";
const NOT_CONFIRMED_CONNECT: &str = "잠시 뒤 다시 연결하세요.";
const NOT_CONFIRMED_RESTART_CONNECT: &str =
    "PC를 다시 시작하세요. 켜지면 인터넷이 VPN 없이 열릴 수 있으니 바로 다시 연결하세요.";
const START_AGAIN: &str = "조금 뒤 \"서비스 시작\"을 다시 누르세요.";
const START_BUTTON: &str = "\"서비스 시작\"을 누르세요.";
const RECHECK_SOON: &str = "잠시 뒤 \"다시 확인\"을 누르세요.";
const RELEASE_IF_BLOCKED: &str =
    "인터넷이 막힌 채 풀리지 않으면 \"보호 없이 인터넷 쓰기…\"로 연결과 차단을 푸세요.";
/// 막힌 화면의 해제 버튼. 실패 상자가 이 이름으로 버튼을 가리킨다.
const RELEASE: &str = "보호 없이 인터넷 쓰기…";
const START_CANCEL_HINT: &str =
    "서비스가 연결 시작을 마친 뒤에 취소됩니다. 길면 1분 반쯤 걸립니다.";

const RECOVERING_BAND: &str = "인터넷 막힘 · 다시 이어지면 열립니다";
const BLOCKED_BAND: &str = "인터넷 막힘 · 아래에서 풀 방법을 고르세요";
const WAITING: &str = "서비스의 답을 기다리는 중…";
const MISSING: &str = "서비스가 알려 주지 않음";
const GUIDE: &str = "사용 설명서";
const OPEN_GUIDE: &str = "사용 설명서 열기";
const NO_PROTECTION_BAND: &str = "인터넷 사용 가능 · 보호 없음";
const LEAKING_BAND: &str = "일부 인터넷이 보호 없이 나갈 수 있음";
const RELEASE_HINT: &str = "해제하면 VPN 없이 지금 회선 그대로 나갑니다.";
const SERVICE_SAID: &str = "서비스가 알린 내용: ";
/// 실패 상자가 제 글이 아니라 그때 상태의 글을 실을 때의 머리말. 그 글이 막힌 까닭만은 아니다(경과가 붙기도 한다).
const STATE_SAID: &str = "지금 상태에 대해 서비스가 알린 내용: ";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Span {
    pub text: String,
    pub bold: bool,
}

fn plain(text: impl Into<String>) -> Span {
    Span {
        text: text.into(),
        bold: false,
    }
}

fn bold(text: impl Into<String>) -> Span {
    Span {
        text: text.into(),
        bold: true,
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Action {
    pub label: String,
    /// 화면 쪽이 아는 이름: connect, disconnect, reconnect, recheck, start, dismissNote(서비스나 기억을 바꿈),
    /// askRelease, askCancel, openPicker, openDetail, closeSheet(화면 안에서만),
    /// openGuide(파일만 연다. 상태도 실패 상자도 건드리지 않는다).
    pub act: &'static str,
    pub argument: Option<String>,
    /// 화면 글자가 같은 버튼을 가르는 접근성 이름.
    pub name: Option<String>,
    /// "pri"(주 버튼), "txt"(글자 버튼), ""(보통).
    pub kind: &'static str,
    pub disabled: bool,
    /// 겹친 창이 열릴 때 처음 초점을 받는다.
    pub focus: bool,
}

fn action(label: &str, act: &'static str, kind: &'static str) -> Action {
    Action {
        label: label.into(),
        act,
        kind,
        ..Action::default()
    }
}

/// 사용 설명서를 여는 버튼(명세 15.17절).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Guide {
    pub action: Action,
    /// 열지 못했을 때 버튼 옆에 두는 글.
    pub failed: Option<&'static str>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Notice {
    pub title: Option<String>,
    pub text: String,
    /// "자세히" 안에 번호를 붙여 차례로 그리는 할 일. 하나뿐인 목록은 만들지 않는다.
    pub steps: Vec<String>,
    /// "자세히" 안에 접는 글. 번호 목록이 있으면 그 아래에 그린다.
    pub detail: Option<String>,
    pub action: Option<Action>,
    /// 글 바로 아래, "자세히" 위에 그린다.
    pub guide: Option<Guide>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Row {
    pub label: String,
    pub value: String,
    pub muted: bool,
    pub toggle: Option<Toggle>,
    pub guide: Option<Guide>,
}

/// 설정의 켜고 끄는 스위치.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Toggle {
    pub act: &'static str,
    pub on: bool,
    /// 바꾸지 못했을 때 그 줄 아래에 두는 한 줄.
    pub failed: Option<&'static str>,
}

fn row(label: &str, value: impl Into<String>) -> Row {
    Row {
        label: label.into(),
        value: value.into(),
        ..Row::default()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Card {
    pub icon: &'static str,
    pub name: String,
    pub description: String,
    pub action: Action,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Cards {
    pub title: String,
    pub items: Vec<Card>,
    pub caption: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ExitRow {
    pub icon: &'static str,
    pub title: String,
    pub description: String,
    pub pick: Option<Action>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Sheet {
    pub label: String,
    pub title: String,
    pub text: Vec<Span>,
    pub actions: Vec<Action>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Sheets {
    pub pick: Option<Sheet>,
    pub release: Option<Sheet>,
    pub cancel: Option<Sheet>,
    /// 끝내기 확인. 떠 있는 동안 상태가 바뀌어도 닫지 않고 본문만 바꾼다(명세 15.14절).
    pub quit: Sheet,
}

/// 트레이 아이콘과 메뉴(명세 8장, 15.6절).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Tray {
    /// tray-icons의 파일 이름 앞부분.
    pub icon: &'static str,
    /// 누를 수 없는 첫 항목이자 아이콘의 풍선 글.
    pub first: String,
    pub items: Vec<Action>,
    pub quit: Action,
}

/// Windows 알림(명세 15.7절). 기본 종류로 보낸다: 지우거나 Windows의 만료(3일)까지 알림 센터에 남는다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toast {
    pub kind: &'static str,
    pub title: String,
    pub text: String,
}

/// 알림의 버튼. 누르면 창을 띄우고 메인 화면으로 간다.
pub const TOAST_BUTTON: &str = "HomeVPN 열기";
/// 확인 불가가 이만큼 이어지면 알린다. 서비스가 다시 뜨는 약 1초보다 넉넉히 길게.
const UNKNOWN_TOAST_SECONDS: u64 = 10;
/// 복구 중과 다시 연결됨은 같은 종류를 이 안에 다시 보내지 않는다.
const TOAST_REPEAT_SECONDS: u64 = 60;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Node {
    pub icon: &'static str,
    pub label: String,
    pub note: &'static str,
    pub exit: bool,
    pub via: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Link {
    /// "ok", "try", "cut", "idle".
    pub kind: &'static str,
    pub mark: &'static str,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Route {
    pub label: String,
    pub nodes: Vec<Node>,
    pub links: Vec<Link>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Section {
    pub title: String,
    pub rows: Vec<Row>,
    pub caption: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Detail {
    pub route: Option<Route>,
    /// 출구를 몰라 경로 그림을 그리지 못할 때 그 자리에 두는 한 줄.
    pub route_note: Option<&'static str>,
    pub caption: Option<String>,
    pub sections: Vec<Section>,
}

/// 누른 뒤 상태가 바뀌기 전. 화면 쪽은 그 버튼에 진행 표시를 하고 다른 버튼을 막는다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct BusyView {
    pub act: String,
    pub argument: Option<String>,
    /// 1초가 지나도 바뀌지 않아 "기다리는 중" 한 줄을 보인다.
    pub waiting: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Labels {
    pub settings: &'static str,
    pub detail: &'static str,
    pub back: &'static str,
    pub more: &'static str,
    /// 번호 목록 위에 두는 한 줄.
    pub steps_lead: &'static str,
    /// 버튼 이름이 아닌 따옴표. 화면은 버튼 이름의 따옴표만 굵은 글씨로 바꾼다.
    pub plain_quote: &'static str,
    /// 누른 뒤 1초가 지나도 서비스의 답이 없을 때 버튼 아래에 두는 글.
    pub waiting: &'static str,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct View {
    /// 이 값이 바뀌면 화면 쪽이 열려 있던 확인 창과 안내 창을 닫는다.
    pub key: String,
    pub tone: &'static str,
    pub icon: &'static str,
    pub title: String,
    pub sub: Vec<Span>,
    pub sub_detail: Option<String>,
    pub band: String,
    pub band_icon: &'static str,
    /// 메인이 아닌 화면의 상태 띠에 쓰는 짧은 말.
    pub band_short: String,
    /// 설명문이 사용 설명서를 가리킬 때 띠 바로 아래에 그린다.
    pub guide: Option<Guide>,
    pub firewall: Option<Notice>,
    pub failure: Option<Notice>,
    pub todo: Option<Notice>,
    pub rows: Vec<Row>,
    pub note: Option<String>,
    pub detail_link: Option<Action>,
    pub cards: Option<Cards>,
    pub exit_row: Option<ExitRow>,
    pub actions: Vec<Action>,
    pub hint: Option<String>,
    pub busy: Option<BusyView>,
    pub sheets: Sheets,
    pub detail: Detail,
    pub settings: Vec<Section>,
    pub labels: Labels,
    pub tray: Tray,
}

/// 출구를 부르는 말(명세 15.1절). 문장에는 설정의 이름을 넣지 않고 종류로 정한 이름을 쓴다.
/// "서울"은 이 배포의 클라우드 출구가 서울 리전이라 쓰는 이름이다.
struct Words {
    name: String,
    full: String,
    description: String,
    icon: &'static str,
    node: String,
    /// "(으)로".
    toward: &'static str,
    /// "이/가".
    subject: &'static str,
    /// "와/과".
    with: &'static str,
    home: bool,
}

/// 설정에 있는 출구의 말. 같은 종류가 둘 이상이면 보조 글 자리에 설정의 이름을 보여 가른다.
fn known_words(memory: &Memory, configured: &str) -> Words {
    // 연결된 동안 설정에서 그 출구가 빠진 경우다. 종류를 지어내지 않고 설정의 이름을 보조 글에 둔다.
    let Some(kind) = memory.kind(configured) else {
        return Words {
            name: "출구".into(),
            full: "출구".into(),
            description: configured.into(),
            icon: "server",
            node: "출구".into(),
            toward: "로",
            subject: "가",
            with: "와",
            home: false,
        };
    };
    let same_kind = memory
        .exits
        .iter()
        .filter(|known| known.kind == Some(kind))
        .count();
    let mut words = words(kind);
    if same_kind > 1 {
        words.description = configured.into();
    }
    words
}

fn words(kind: Kind) -> Words {
    match kind {
        Kind::Home => Words {
            name: "집".into(),
            full: "우리 집".into(),
            description: "우리 집 인터넷 회선".into(),
            icon: "home",
            node: "집 PC".into(),
            toward: "으로",
            subject: "이",
            with: "과",
            home: true,
        },
        Kind::Cloud => Words {
            name: "서울".into(),
            full: "서울 서버".into(),
            description: "AWS 서울 서버".into(),
            icon: "server",
            node: "서울 서버".into(),
            toward: "로",
            subject: "가",
            with: "와",
            home: false,
        },
    }
}

enum Screen<'a> {
    NoConfig(Option<&'a str>),
    Off,
    OffBlocked(Config, Vpn),
    Connecting(&'a Active),
    On(&'a Active),
    Recovering(&'a Active),
    /// 차단됨인데 서비스가 스스로 복구를 기다리는 구간(명세 15.9절).
    Rechecking(&'a Active),
    Blocked(&'a Active),
    /// 출구를 모르는 채 보호되지 않는 경우에는 안이 비어 있다.
    Unprotected(Option<&'a Active>),
    /// 설정 파일을 읽지 못하고 연결 프로세스가 있다: (서비스의 문장, 차단표가 있는지).
    Unconfigured(Option<&'a str>, bool),
    Unstated(&'a str),
    Leaving,
    Unknown(Reach),
}

impl<'a> Screen<'a> {
    /// 기억까지 본 화면. 해제를 보낸 뒤에는 서비스가 아직 앞의 상태를 알려도 "하는 중"이다.
    fn of(observed: &'a Observed, memory: &Memory) -> Self {
        let released = memory.busy.as_ref().is_some_and(|busy| busy.release);
        match observed {
            Observed::Active(_)
            | Observed::OffBlocked(..)
            | Observed::Exposed
            | Observed::Unstated(_)
            | Observed::Unconfigured { .. }
                if released && RELEASE_SHOWS_LEAVING_AT_ONCE =>
            {
                Screen::Leaving
            }
            // 연결을 시작하는 중에 누른 늦은 취소.
            Observed::Off | Observed::Unreachable(_)
                if released && memory.starting && RELEASE_SHOWS_LEAVING_AT_ONCE =>
            {
                Screen::Leaving
            }
            _ => Screen::raw(observed),
        }
    }

    /// 판정 순서: 응답 없음, 꺼짐, 차단표 없음(보호되지 않음), 그다음이 서비스가 말한 상태다.
    fn raw(observed: &'a Observed) -> Self {
        match observed {
            Observed::NoConfig { unreadable } => Screen::NoConfig(unreadable.as_deref()),
            Observed::Off => Screen::Off,
            Observed::OffBlocked(config, vpn) => Screen::OffBlocked(*config, *vpn),
            Observed::Pending => Screen::Leaving,
            Observed::Unreachable(reach) => Screen::Unknown(*reach),
            Observed::Exposed => Screen::Unprotected(None),
            Observed::Unstated(sentence) => Screen::Unstated(sentence),
            Observed::Unconfigured {
                unreadable,
                killswitch_active,
            } => Screen::Unconfigured(unreadable.as_deref(), *killswitch_active),
            Observed::Active(active) if !active.killswitch_active => {
                Screen::Unprotected(Some(active))
            }
            Observed::Active(active) => match active.state {
                ActiveState::Connecting => Screen::Connecting(active),
                ActiveState::Connected => Screen::On(active),
                ActiveState::Recovering => Screen::Recovering(active),
                ActiveState::Blocked if active.awaiting_recovery => Screen::Rechecking(active),
                ActiveState::Blocked => Screen::Blocked(active),
            },
        }
    }

    fn name(&self) -> &'static str {
        match self {
            Screen::NoConfig(_) => "noconfig",
            Screen::Off => "off",
            Screen::OffBlocked(_, Vpn::Off) => "offblocked",
            Screen::OffBlocked(_, Vpn::Unknown) => "blockedunknown",
            Screen::Rechecking(_) => "rechecking",
            Screen::Connecting(_) => "connecting",
            Screen::On(_) => "on",
            Screen::Recovering(_) => "recovering",
            Screen::Blocked(_) => "blocked",
            Screen::Unprotected(_) => "unprotected",
            Screen::Unconfigured(_, true) => "unconfigured-blocked",
            Screen::Unconfigured(_, false) => "unconfigured-open",
            Screen::Unstated(_) => "unstated",
            Screen::Leaving => "leaving",
            Screen::Unknown(Reach::Checking) => "unknown-checking",
            Screen::Unknown(Reach::Stopped) => "unknown-stopped",
            Screen::Unknown(Reach::NotInstalled) => "unknown-notinstalled",
            Screen::Unknown(Reach::Hung) => "unknown-hung",
        }
    }

    fn active(&self) -> Option<&'a Active> {
        match self {
            Screen::Connecting(active)
            | Screen::On(active)
            | Screen::Recovering(active)
            | Screen::Rechecking(active)
            | Screen::Blocked(active) => Some(active),
            Screen::Unprotected(active) => *active,
            _ => None,
        }
    }

    /// 인터넷이 실제로 막혀 있는 상태. "막힘"을 말하는 모든 문구가 이것만 본다.
    fn net_blocked(&self) -> bool {
        match self {
            Screen::Connecting(_) => CONNECTING_BLOCKS,
            Screen::Recovering(_)
            | Screen::Rechecking(_)
            | Screen::Blocked(_)
            | Screen::OffBlocked(..) => true,
            _ => false,
        }
    }

    fn trying(&self) -> bool {
        matches!(
            self,
            Screen::Connecting(_) | Screen::Recovering(_) | Screen::Rechecking(_)
        )
    }

    /// 출구 바꾸기는 연결됐거나 막혀 있을 때만 둔다.
    fn can_pick(&self) -> bool {
        matches!(
            self,
            Screen::Connecting(_)
                | Screen::On(_)
                | Screen::Recovering(_)
                | Screen::Rechecking(_)
                | Screen::Blocked(_)
        )
    }
}

/// 서비스가 알린 것이 달라지는 단위(명세 15.8절): 상태, 차단표 유무, 출구, 해제의 시작, 응답 없음.
/// 경로만 바뀐 것, 마지막 확인 시각, 쓴 양은 넣지 않는다.
pub fn key(observed: &Observed) -> String {
    screen_key(&Screen::raw(observed))
}

fn screen_key(screen: &Screen) -> String {
    match screen.active() {
        Some(active) => format!("{}/{}", screen.name(), active.exit),
        None => screen.name().into(),
    }
}

pub fn view(observed: &Observed, memory: &Memory, now: u64) -> View {
    let screen = Screen::of(observed, memory);
    let exit_name = screen
        .active()
        .map(|active| active.exit.as_str())
        .or(memory.last_exit.as_deref())
        // 꺼짐인데 막혀 있을 때는 서비스가 출구를 모른다. 전에 본 출구를 지금의 출구처럼 보이지 않는다.
        .filter(|_| {
            !matches!(
                screen,
                Screen::OffBlocked(..)
                    | Screen::Unprotected(None)
                    | Screen::Unconfigured(..)
                    | Screen::Unstated(_)
            )
        });
    let exit = exit_name.map(|name| known_words(memory, name));
    let mut view = main(&screen, exit.as_ref(), exit_name, memory, now);
    let release = buttons(&mut view).any(|action| action.label == RELEASE);
    let connect = buttons(&mut view).any(|action| matches!(action.act, "connect" | "reconnect"));
    let below = Below { release, connect };
    let failure = memory
        .failure
        .as_ref()
        .filter(|failure| drawn(failure, &screen))
        .map(|failure| failure_notice(failure, &screen, late(memory, now), below));
    view.key = screen_key(&screen);
    if !SHOW_FIREWALL_NOTES {
        view.firewall = None;
    }
    view.busy = memory
        .busy
        .as_ref()
        .filter(|_| !matches!(screen, Screen::Leaving))
        // 닿지 않는 동안 남겨 둔 연결·해제의 기억으로 "서비스 시작"과 "다시 확인"을 막지 않는다.
        .filter(|busy| !matches!(screen, Screen::Unknown(_)) || busy.act == "start")
        .map(|busy| BusyView {
            act: busy.act.clone(),
            argument: busy.argument.clone(),
            waiting: now.saturating_sub(busy.since) >= 1,
        });
    view.band_short = match screen {
        Screen::Unprotected(_) | Screen::Unconfigured(_, false) => "보호 없이 나갈 수 있음".into(),
        Screen::Unknown(Reach::Checking) if memory.starting => "연결을 시작하는 중".into(),
        _ => view.band.split(" · ").next().unwrap_or_default().into(),
    };
    // 출구가 하나뿐이면 바꿀 곳이 없어 바꾸기를 두지 않는다.
    let can_pick = screen.can_pick() && memory.exits.len() > 1;
    view.exit_row = exit_row(&screen, exit.as_ref(), can_pick);
    let keeps_todo = matches!(
        screen,
        Screen::Leaving | Screen::OffBlocked(Config::Missing | Config::Unreadable, Vpn::Off)
    );
    if failure.is_some() && !keeps_todo {
        // 실패 상자가 뜬 동안 그 화면의 다른 안내는 접는다. 끝나지 않는 해제의 손 복구 안내와, 그 화면의
        // 버튼("다시 확인")을 혼자 설명하는 설정 파일 안내는 남긴다.
        view.todo = None;
        if let Some(cards) = &mut view.cards {
            cards.caption = None;
        }
    }
    view.failure = failure;
    if memory.guide {
        place_guide(&mut view, memory);
    }
    if let Some(busy) = &view.busy {
        // 누른 버튼만 진행으로 두고 다른 버튼을 막는다. 해제 계열은 막지 않는다(막힌 사람이 풀 수 있어야 한다).
        let (act, argument) = (busy.act.clone(), busy.argument.clone());
        for action in buttons(&mut view) {
            let pressed = action.act == act && action.argument == argument;
            let releases = matches!(action.act, "disconnect" | "askRelease" | "askCancel");
            action.disabled = !pressed && !releases;
        }
    } else if memory.starting {
        let mut waiting = false;
        for action in buttons(&mut view).filter(|action| action.act == "connect") {
            action.disabled = true;
            waiting = true;
        }
        // 막을 연결 버튼이 없는 화면의 안내와 늦은 취소 버튼의 안내는 덮지 않는다.
        if waiting && view.hint.as_deref() != Some(START_CANCEL_HINT) {
            view.hint = Some(WAITING.into());
        }
    }
    view.sheets = sheets(&screen, memory, can_pick);
    view.tray = tray(&screen, exit.as_ref(), exit_name, memory, &view, now);
    view.detail = detail(&screen, exit.as_ref(), now);
    view.settings = settings(memory);
    view.labels = Labels {
        settings: "설정",
        detail: "연결 상세",
        back: "뒤로",
        more: "자세히",
        steps_lead: "차례로 해 보고, 되면 멈추세요.",
        plain_quote: "\"사용 안 함\"",
        waiting: WAITING,
    };
    view
}

fn guide(label: &str, kind: &'static str, memory: &Memory) -> Guide {
    Guide {
        action: Action {
            name: (label != OPEN_GUIDE).then(|| OPEN_GUIDE.into()),
            ..action(label, "openGuide", kind)
        },
        failed: memory
            .guide_failed
            .then_some("열지 못했습니다. 설치 폴더를 보세요."),
    }
}

/// 설명서를 가리키는 글 아래에 버튼을 하나만 둔다. 상자의 글을 먼저 친다.
fn place_guide(view: &mut View, memory: &Memory) {
    let button = Some(guide(OPEN_GUIDE, "txt", memory));
    for notice in [&mut view.failure, &mut view.todo].into_iter().flatten() {
        // 접힌 글만 가리켜도 둔다. 접힌 채로 버튼이 보여야 한다.
        let folded = notice.steps.iter().chain(&notice.detail);
        if folded
            .chain([&notice.text])
            .any(|text| text.contains(GUIDE))
        {
            notice.guide = button;
            return;
        }
    }
    if view.sub.iter().any(|span| span.text.contains(GUIDE)) {
        view.guide = button;
    }
}

/// 메인 화면의 버튼 전부(겹친 창의 버튼과, 명령을 기다리는 동안에도 막지 않는 "사용 설명서 열기"는 빼고).
fn buttons(view: &mut View) -> impl Iterator<Item = &mut Action> {
    let cards = view.cards.iter_mut().flat_map(|cards| &mut cards.items);
    let pick = view.exit_row.iter_mut().filter_map(|row| row.pick.as_mut());
    let firewall = view
        .firewall
        .iter_mut()
        .filter_map(|note| note.action.as_mut());
    view.actions
        .iter_mut()
        .chain(cards.map(|card| &mut card.action))
        .chain(pick)
        .chain(firewall)
        .chain(view.detail_link.iter_mut())
}

fn main(
    screen: &Screen,
    exit: Option<&Words>,
    exit_name: Option<&str>,
    memory: &Memory,
    now: u64,
) -> View {
    let full = exit.map(|exit| exit.full.as_str()).unwrap_or_default();
    let toward = exit.map(|exit| exit.toward).unwrap_or_default();
    let other_exits = if memory.exits.len() == 1 {
        ""
    } else {
        " 다른 출구로 넘어가지 않습니다."
    };
    let exit_argument = exit_name.map(String::from);
    let late_start = memory.starting
        && memory
            .starting_since
            .is_some_and(|since| now.saturating_sub(since) >= START_CANCEL_AFTER_SECONDS);
    let release = action(RELEASE, "askRelease", "txt");
    match screen {
        Screen::NoConfig(unreadable) => View {
            tone: "off",
            icon: "ask",
            title: match unreadable {
                Some(_) => "설정 파일을 읽지 못했습니다".into(),
                None => "설정 파일이 없습니다".into(),
            },
            sub: vec![plain(match unreadable {
                Some(_) => "설정 파일에 잘못된 곳이 있습니다. 사용 설명서의 설치 절차에 맞게 고친 뒤 \"다시 확인\"을 누르세요. VPN은 꺼져 있습니다.",
                None => "HomeVPN을 쓰려면 출구와 키가 적힌 설정 파일이 필요합니다. 사용 설명서의 설치 절차를 따라 만든 뒤 \"다시 확인\"을 누르세요. VPN은 꺼져 있습니다.",
            })],
            // 출구가 하나도 없는 설정은 서비스의 문장 없이 이 화면이 된다.
            sub_detail: unreadable
                .filter(|sentence| !sentence.is_empty())
                .map(|sentence| format!("{SERVICE_SAID}{sentence}")),
            band: NO_PROTECTION_BAND.into(),
            band_icon: "wifi",
            actions: vec![action("다시 확인", "recheck", "pri")],
            ..View::default()
        },
        // 이 상태에서는 서비스가 연결을 거부한다. 해제만 된다(명세 15.13절).
        Screen::OffBlocked(_, Vpn::Unknown) => View {
            tone: "warn",
            icon: "stop",
            title: "인터넷이 막혀 있습니다".into(),
            // 꺼졌는지 서비스도 모른다. "VPN은 꺼져 있는데"라고 하지 않는다.
            sub: vec![
                bold("어느 출구에 연결돼 있었는지 알 수 없습니다."),
                plain(" HomeVPN의 연결 기록을 읽지 못했습니다."),
            ],
            band: "인터넷 막힘 · 풀려면 아래 버튼을 누르세요".into(),
            band_icon: "stop",
            todo: Some(Notice {
                text: "다시 보호하려면 먼저 차단을 푼 뒤 출구를 골라 연결하세요. 차단을 푼 때부터 새 연결이 확인될 때까지는 VPN 없이 나갑니다.".into(),
                ..Notice::default()
            }),
            actions: vec![action(RELEASE, "askRelease", "")],
            ..View::default()
        },
        Screen::Off | Screen::OffBlocked(..) => {
            let blocked = matches!(screen, Screen::OffBlocked(..));
            // 막혀 있는데 설정이 없거나 깨져 출구 칸을 그릴 수 없다(명세 15.10절).
            let no_config = match screen {
                Screen::OffBlocked(Config::Missing, _) => Some("설정 파일이 없습니다"),
                Screen::OffBlocked(Config::Unreadable, _) => Some("설정 파일을 읽지 못했습니다"),
                _ => None,
            };
            let single = memory.exits.len() == 1;
            // 같은 종류의 출구가 둘 이상인 설정은 다루지 않는다. 종류의 첫 출구로 조용히 연결하지 않는다.
            let unsupported = [Kind::Home, Kind::Cloud].into_iter().any(|kind| {
                memory.exits.iter().filter(|known| known.kind == Some(kind)).count() > 1
            });
            View {
            tone: if blocked { "warn" } else { "off" },
            icon: if blocked { "stop" } else { "off" },
            title: if blocked { "인터넷이 막혀 있습니다" } else { "VPN이 꺼져 있습니다" }.into(),
            sub: match screen {
                Screen::OffBlocked(..) => vec![bold("VPN은 꺼져 있는데 차단이 남아 있습니다.")],
                // 서비스가 연결을 막 받았으면 차단이 이미 걸려 있을 수 있다.
                _ if memory.starting => Vec::new(),
                _ => vec![plain("지금 쓰는 회선 그대로 인터넷에 나갑니다.")],
            },
            band: if blocked {
                BLOCKED_BAND
            } else if memory.starting {
                STARTING_BAND
            } else {
                NO_PROTECTION_BAND
            }.into(),
            band_icon: if blocked {
                "stop"
            } else if memory.starting {
                "spin"
            } else {
                "wifi"
            },
            actions: match (blocked, no_config) {
                (true, Some(_)) => vec![action("다시 확인", "recheck", ""), release],
                (true, None) => vec![release],
                (false, _) if late_start => vec![action("연결 취소", "disconnect", "txt")],
                (false, _) => Vec::new(),
            },
            hint: (!blocked && late_start).then(|| START_CANCEL_HINT.into()),
            todo: if let Some(title) = no_config {
                Some(Notice {
                    title: Some(title.into()),
                    text: format!(
                        "연결하려면 설정 파일이 필요합니다. 사용 설명서의 설치 절차를 따라 {} 뒤 \"다시 확인\"을 누르세요. 그 전에 인터넷을 쓰려면 차단을 풀어야 합니다.",
                        if matches!(screen, Screen::OffBlocked(Config::Missing, _)) { "만든" } else { "고친" }
                    ),
                    detail: memory
                        .config_error
                        .as_ref()
                        .filter(|_| matches!(screen, Screen::OffBlocked(Config::Unreadable, _)))
                        .map(|sentence| format!("{SERVICE_SAID}{sentence}")),
                    ..Notice::default()
                })
            } else { unsupported.then(|| Notice {
                title: Some("이 설정은 앱에서 연결할 수 없습니다".into()),
                text: "같은 종류의 출구가 둘 이상인 설정은 아직 앱이 다루지 못합니다. 명령줄에서 연결하세요.".into(),
                ..Notice::default()
            }) },
            cards: (!unsupported && no_config.is_none()).then(|| Cards {
                title: if single { "출구" } else { "출구를 골라 연결" }.into(),
                items: memory
                    .exits
                    .iter()
                    .map(|known| {
                        let words = known_words(memory, &known.name);
                        Card {
                            icon: words.icon,
                            action: Action {
                                argument: Some(known.name.clone()),
                                name: Some(format!("{}{} 연결", words.name, words.toward)),
                                ..action("연결", "connect", "pri")
                            },
                            name: words.name,
                            description: words.description,
                        }
                    })
                    .collect(),
                caption: Some(if blocked {
                    "연결하면 보호가 이어집니다. 연결하지 않고 인터넷을 쓰려면 차단을 풀어야 합니다."
                } else if single {
                    "연결이 끊기면 보호 없이 나가지 않도록 인터넷을 막습니다."
                } else {
                    "출구는 직접 바꿀 때만 바뀝니다. 연결이 끊겨도 다른 출구로 넘어가지 않고, 인터넷을 막습니다."
                }.into()),
            }),
            ..View::default()
            }
        }
        Screen::Connecting(_) => {
            // 차단을 남긴 채 연결만 멈추는 명령이 없다. 꺼짐에서 시작하지 않은 연결의 취소는 보호가 풀린다고 묻는다.
            let (cancel, hint) = if memory.from_off {
                (
                    action("연결 취소", "disconnect", "txt"),
                    "취소하면 연결 전처럼 VPN 없이 지금 회선 그대로 나갑니다.",
                )
            } else {
                (
                    action("연결 취소…", "askCancel", "txt"),
                    "취소하면 차단도 풀립니다. 누르면 한 번 더 묻습니다.",
                )
            };
            View {
                tone: "info",
                icon: "spin",
                title: format!("{full}에 연결하는 중"),
                sub: vec![plain("연결하고 확인하는 중…")],
                band: CONNECTING_BAND.into(),
                band_icon: "stop",
                firewall: memory.firewall_note.then(|| Notice {
                    title: Some("Windows 방화벽 알림이 뜰 수 있습니다".into()),
                    text: "집에 처음 연결할 때 한 번 뜹니다. 이 알림은 허용하지 않아도 연결됩니다.".into(),
                    ..Notice::default()
                }),
                actions: vec![cancel],
                hint: Some(hint.into()),
                ..View::default()
            }
        }
        Screen::On(active) => {
            let home = exit.is_some_and(|exit| exit.home);
            let relay = active.path == Some(Path::Relay);
            View {
                tone: "ok",
                icon: "check",
                title: format!("{full}{toward} 연결됨"),
                sub: match (home, active.path) {
                    (true, Some(Path::Relay)) => {
                        vec![bold("중계 연결"), plain(" · 출구는 그대로 집입니다.")]
                    }
                    (true, Some(Path::Direct)) => {
                        vec![bold("직접 연결"), plain(" · 이 PC와 집 PC가 바로 이어져 있습니다.")]
                    }
                    (true, None) => vec![plain("연결됨")],
                    (false, _) => vec![plain(format!("{full}에 바로 이어져 있습니다."))],
                },
                band: "인터넷 사용 가능 · 보호 중".into(),
                band_icon: "check",
                firewall: memory.firewall_note.then(|| Notice {
                    title: Some("Windows 방화벽 알림이 떴나요?".into()),
                    text: "이 알림은 허용하지 않아도 됩니다. 연결은 이미 확인됐습니다.".into(),
                    action: Some(action("확인", "dismissNote", "")),
                    ..Notice::default()
                }),
                rows: if home && relay {
                    vec![row("이번 달 중계", MISSING)]
                } else {
                    Vec::new()
                },
                detail_link: Some(action("연결 상세 보기", "openDetail", "txt")),
                actions: vec![action("연결 해제", "disconnect", "")],
                hint: Some(RELEASE_HINT.into()),
                ..View::default()
            }
        }
        Screen::Recovering(_) => View {
            tone: "info",
            icon: "spin",
            title: "다시 연결하는 중".into(),
            sub: vec![plain(format!(
                "회선이 끊기거나 바뀌어 {full}{toward} 다시 잇고 있습니다.{other_exits}"
            ))],
            band: RECOVERING_BAND.into(),
            band_icon: "stop",
            note: Some("최대 5분 동안 다시 잇습니다. 못 이으면 막은 채로 멈춥니다. 그때 다시 연결하거나 해제할 수 있습니다.".into()),
            actions: vec![release],
            ..View::default()
        },
        // 아직 복구를 시작하지 않았고 끊긴 것인지도 확정이 아니다. 복구 중의 틀에 다른 글을 쓰고 "다시 연결"을 두지 않는다
        // (이 구간의 연결은 서비스가 거부한다).
        Screen::Rechecking(_) => View {
            tone: "info",
            icon: "spin",
            title: "연결을 다시 확인하는 중".into(),
            sub: vec![plain(format!(
                "{full}{} 응답하지 않습니다. 회선이 끊긴 것이면 곧 스스로 다시 잇습니다.{other_exits}",
                exit.map(|exit| exit.subject).unwrap_or_default()
            ))],
            band: RECOVERING_BAND.into(),
            band_icon: "stop",
            actions: vec![release],
            ..View::default()
        },
        // 터널 응답 없음도 이 화면이다. 서비스가 준 문장을 읽어 원인을 가르지 않는다.
        Screen::Blocked(active) => View {
            tone: "warn",
            icon: "stop",
            title: "보호를 위해 인터넷을 막았습니다".into(),
            sub: vec![bold("연결이 확인되지 않습니다.")],
            band: BLOCKED_BAND.into(),
            band_icon: "stop",
            todo: Some(Notice {
                text: "다시 연결해 보세요.".into(),
                detail: active
                    .error
                    .as_ref()
                    .map(|sentence| format!("{SERVICE_SAID}{sentence}")),
                ..Notice::default()
            }),
            actions: vec![
                Action {
                    argument: exit_argument,
                    ..action("다시 연결", "connect", "pri")
                },
                release,
            ],
            ..View::default()
        },
        Screen::Unprotected(_) => View {
            tone: "bad",
            icon: "warn",
            title: "보호되지 않고 있습니다".into(),
            sub: vec![plain("차단 규칙이 사라졌습니다. 인터넷이 VPN 밖으로 나갈 수 있습니다. 다른 프로그램이 방화벽 규칙을 지웠을 수 있습니다.")],
            band: LEAKING_BAND.into(),
            band_icon: "warn",
            todo: Some(Notice {
                text: "해제한 뒤 다시 연결하면 차단 규칙을 새로 겁니다.".into(),
                ..Notice::default()
            }),
            actions: vec![
                Action {
                    argument: exit_argument,
                    ..action("해제 후 다시 연결", "reconnect", "pri")
                },
                action("연결 해제", "disconnect", ""),
            ],
            hint: Some("다시 연결도 먼저 해제하므로, 차단을 새로 걸 때까지 잠깐 VPN 없이 나갑니다.".into()),
            ..View::default()
        },
        // 막혔다고도 보호 중이라고도 하지 않는다. 차단표가 걸려 있다는 것만 사실로 말한다(명세 15.15절).
        Screen::Unconfigured(unreadable, killswitch_active) => View {
            tone: "bad",
            icon: if *killswitch_active { "ask" } else { "warn" },
            title: "연결 상태를 확인할 수 없습니다".into(),
            sub: vec![bold(if *killswitch_active {
                "VPN으로 나가고 있는지, 인터넷이 막혀 있는지 알 수 없습니다."
            } else {
                "VPN 연결이 남아 있는데 차단이 없습니다. 인터넷이 VPN 밖으로 나갈 수 있습니다."
            })],
            band: if *killswitch_active {
                "인터넷이 되는지 알 수 없음 · 차단은 걸려 있음"
            } else {
                LEAKING_BAND
            }
            .into(),
            band_icon: if *killswitch_active { "ask" } else { "warn" },
            todo: Some(Notice {
                title: Some(match unreadable {
                    Some(_) => "설정 파일을 읽지 못했습니다".into(),
                    None => "설정 파일이 없습니다".into(),
                }),
                text: format!(
                    "{} 어느 출구에 어떻게 연결돼 있는지 확인할 수 없습니다. 설정 파일을 되돌린 뒤 \"다시 확인\"을 누르세요. 그 전에 연결과 차단을 풀 수도 있습니다.",
                    if unreadable.is_some() { "설정 파일을 읽지 못해" } else { "설정 파일이 없어" }
                ),
                steps: Vec::new(),
                detail: unreadable
                    .filter(|sentence| !sentence.is_empty())
                    .map(|sentence| format!("{SERVICE_SAID}{sentence}")),
                action: None,
                guide: None,
            }),
            actions: vec![
                action("다시 확인", "recheck", ""),
                if *killswitch_active {
                    release
                } else {
                    action("연결 해제", "disconnect", "")
                },
            ],
            ..View::default()
        },
        // 서비스가 스스로 모른다고 답했다. 닿지 못한 것이 아니라 "응답하지 않습니다"를 쓰지 않는다(명세 15.16절).
        Screen::Unstated(sentence) => View {
            tone: "bad",
            icon: "ask",
            title: "연결 상태를 확인할 수 없습니다".into(),
            sub: vec![bold("보호되고 있는지, 인터넷이 막혀 있는지 알 수 없습니다.")],
            band: "보호 여부 알 수 없음".into(),
            band_icon: "ask",
            todo: Some(Notice {
                title: Some("서비스가 상태를 확인하지 못했습니다".into()),
                text: RECHECK_SOON.into(),
                steps: steps(&[RECHECK_SOON, RESTART, RELEASE_IF_BLOCKED]),
                detail: Some(*sentence)
                    .filter(|sentence| !sentence.is_empty())
                    .map(|sentence| format!("{SERVICE_SAID}{sentence}")),
                action: None,
                guide: None,
            }),
            actions: vec![action("다시 확인", "recheck", ""), release],
            ..View::default()
        },
        Screen::Leaving => leaving(exit, memory, now),
        // 멈춤인지 응답 없음인지 판정하기 전과 앱을 켠 뒤 첫 답을 받기 전. "PC를 다시 시작하세요"가 잠깐 떴다 사라지지 않게 한다.
        Screen::Unknown(Reach::Checking) => View {
            tone: "off",
            icon: "spin",
            title: "상태를 확인하는 중".into(),
            sub: vec![plain("HomeVPN 서비스의 응답을 기다리고 있습니다.")],
            band: "보호 여부 확인 중".into(),
            band_icon: "ask",
            // 막힌 데서 시작한 연결일 수 있어 한 번 더 묻는다.
            actions: if late_start {
                vec![action("연결 취소…", "askCancel", "txt")]
            } else {
                Vec::new()
            },
            hint: late_start.then(|| START_CANCEL_HINT.into()),
            ..View::default()
        },
        Screen::Unknown(Reach::NotInstalled) => View {
            tone: "bad",
            icon: "ask",
            title: "HomeVPN 서비스가 설치되지 않았습니다".into(),
            sub: vec![plain("이 앱은 서비스가 있어야 동작합니다. 지금 보호되고 있는지 알 수 없습니다.")],
            band: "보호 여부 알 수 없음".into(),
            band_icon: "ask",
            todo: Some(Notice {
                // 서비스가 없으면 앱에서 해제할 길이 없다. 그 구절을 뺀다.
                text: "사용 설명서의 설치 절차를 따라 서비스를 설치한 뒤 \"다시 확인\"을 누르세요.".into(),
                // 할 일이 하나라 번호 없이 문단으로 둔다.
                detail: Some("인터넷이 막힌 채 풀리지 않으면 PC를 다시 시작한 뒤 사용 설명서의 손 복구 절차를 따르세요.".into()),
                ..Notice::default()
            }),
            actions: vec![action("다시 확인", "recheck", "pri")],
            ..View::default()
        },
        Screen::Unknown(reach) => {
            let (state, todo, todo_steps, actions) = match reach {
                Reach::Stopped => (
                    "멈춰 있습니다",
                    "\"서비스 시작\"으로 켜세요.",
                    steps(&[START_BUTTON, RESTART_AND_RELEASE, BY_HAND]),
                    vec![action("서비스 시작", "start", "pri")],
                ),
                _ => (
                    "응답하지 않습니다",
                    RESTART,
                    steps(&[RESTART_AND_RELEASE, BY_HAND]),
                    Vec::new(),
                ),
            };
            View {
                tone: "bad",
                icon: "ask",
                title: "상태를 확인할 수 없습니다".into(),
                sub: vec![plain(format!("HomeVPN 서비스가 {state}. 지금 보호되고 있는지 알 수 없습니다."))],
                band: "보호 여부 알 수 없음".into(),
                band_icon: "ask",
                todo: Some(Notice {
                    text: todo.into(),
                    steps: todo_steps,
                    ..Notice::default()
                }),
                actions,
                ..View::default()
            }
        }
    }
}

/// 취소나 해제를 누른 때부터 이 시간이 지나면 "끝나지 않음"이다.
pub fn late_seconds(memory: &Memory) -> u64 {
    memory
        .connect_timeout_seconds
        .unwrap_or(UNKNOWN_CONNECT_TIMEOUT_SECONDS)
        .saturating_add(LATE_MARGIN_SECONDS)
}

fn late(memory: &Memory, now: u64) -> bool {
    // 연결을 시작하는 중에 누른 취소는 서비스가 해제를 시작한 것을 볼 때까지 세지 않는다(명세 15.4절).
    memory.leaving.as_ref().is_some_and(|leaving| {
        !leaving.waited_start && now.saturating_sub(leaving.since) > late_seconds(memory)
    })
}

/// 취소하거나 해제하는 중. 차단이 이미 풀렸을 수 있으므로 "막힘"이라고 말하지 않는다.
fn leaving(exit: Option<&Words>, memory: &Memory, now: u64) -> View {
    let (cancel, open) = memory
        .leaving
        .as_ref()
        .map_or((false, false), |leaving| (leaving.cancel, leaving.open));
    // 서울 연결의 취소는 진행 중인 검증이 끝나야 끝난다.
    let slow = cancel && exit.is_some_and(|exit| !exit.home);
    let late = late(memory, now);
    let long = memory
        .leaving
        .as_ref()
        .is_some_and(|leaving| now.saturating_sub(leaving.since) >= LEAVING_LONG_AFTER_SECONDS);
    let (band, band_icon) = if open {
        (LEAKING_BAND, "warn")
    } else if late {
        ("차단이 풀렸는지 알 수 없음", "ask")
    } else {
        ("차단을 푸는 중 · 풀리면 VPN 없이 나가게 됩니다", "spin")
    };
    if late {
        return View {
            tone: "bad",
            icon: "ask",
            title: if cancel {
                "취소가 끝나지 않았습니다".into()
            } else {
                "해제가 끝나지 않았습니다".into()
            },
            sub: vec![plain("서비스는 응답하지만 해제를 끝내지 못하고 있습니다.")],
            band: band.into(),
            band_icon,
            todo: Some(Notice {
                text: "조금 더 기다려도 끝나지 않으면 PC를 다시 시작하세요.".into(),
                steps: steps(&[RESTART_AND_RELEASE, BY_HAND]),
                ..Notice::default()
            }),
            // 해제하는 중에 다시 보낸 해제는 서비스가 바로 거부한다. 그래서 "다시 해제" 버튼을 두지 않는다.
            ..View::default()
        };
    }
    View {
        tone: if open { "bad" } else { "info" },
        icon: "spin",
        title: if cancel {
            "연결을 취소하는 중".into()
        } else {
            "해제하는 중".into()
        },
        sub: vec![plain(match (slow, memory.connect_timeout_seconds) {
            _ if memory
                .leaving
                .as_ref()
                .is_some_and(|leaving| leaving.waited_start) =>
            {
                "서비스가 연결 시작을 마치는 대로 취소합니다.".into()
            }
            (true, Some(seconds)) => {
                format!("진행 중인 확인(최대 {seconds}초)이 있으면 끝난 뒤에 취소됩니다.")
            }
            (true, None) => "진행 중인 확인이 있으면 끝난 뒤에 취소됩니다.".into(),
            (false, _) if long => {
                "평소보다 오래 걸리고 있습니다. 끝날 때까지 기다려 주세요.".into()
            }
            (false, _) => "곧 끝납니다.".into(),
        })],
        band: band.into(),
        band_icon,
        ..View::default()
    }
}

fn exit_row(screen: &Screen, exit: Option<&Words>, can_pick: bool) -> Option<ExitRow> {
    let exit = exit?;
    match screen {
        Screen::NoConfig(_)
        | Screen::Off
        | Screen::OffBlocked(..)
        | Screen::Unconfigured(..)
        | Screen::Unstated(_) => None,
        // 마지막으로 본 값이다. 앱을 막 켜서 모르면 exit가 없어 이 줄이 나오지 않는다.
        Screen::Unknown(_) => Some(ExitRow {
            icon: exit.icon,
            title: format!("마지막으로 알려진 출구: {}", exit.name),
            description: "지금도 그런지는 알 수 없습니다".into(),
            pick: None,
        }),
        _ => Some(ExitRow {
            icon: exit.icon,
            title: format!("출구: {}", exit.name),
            description: exit.description.clone(),
            pick: can_pick.then(|| action("바꾸기", "openPicker", "")),
        }),
    }
}

fn steps(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| item.to_string()).collect()
}

/// 상자가 뜨는 화면의 아래쪽에 있는 버튼. 상자는 있는 버튼만 "아래"라고 가리킨다(디자인 3.14, 3.17).
#[derive(Clone, Copy, Default)]
struct Below {
    /// RELEASE 버튼.
    release: bool,
    /// 연결, 다시 연결, 해제 후 다시 연결.
    connect: bool,
}

impl Stopped {
    /// 누를 연결 버튼이 없는 화면에서 멈춘 "해제 후 다시 연결"의 해제는 여느 해제처럼 안내한다.
    fn without_connect(self, below: Below) -> Stopped {
        match self {
            Stopped::ReleaseThenConnect if !below.connect => Stopped::Release,
            stopped => stopped,
        }
    }
}

fn failure_notice(failure: &Failure, screen: &Screen, late: bool, below: Below) -> Notice {
    // 연결 버튼이 없는 막힌 화면에서는 푸는 길만 말한다.
    let unblock = if below.connect {
        "아래에서 다시 연결하거나 차단을 푸세요."
    } else {
        "아래에서 차단을 풀 수 있습니다."
    };
    let retry = if below.release { RETRY_BELOW } else { RETRY };
    // 누를 연결 버튼이 없으면 연결의 실패는 다시 연결하라는 말과 번호를 뺀다. 차단이 있는 것을 아는 화면에서는 푸는 길을 가리킨다.
    let release_instead = if matches!(
        screen,
        Screen::OffBlocked(..) | Screen::Unconfigured(_, true)
    ) {
        " 아래에서 차단을 풀 수 있습니다."
    } else {
        ""
    };
    // 띠와 제목이 말하는 상태(막힘, 보호 없이 나감, 알 수 없음)는 상자에서 되풀이하지 않는다.
    let (title, text, listed): (String, String, Vec<&str>) = match failure.kind {
        FailureKind::ConnectNotYet => (
            "아직 연결되지 않았습니다".into(),
            format!("연결을 시작했지만 인터넷은 막혀 있습니다. 조금 뒤에도 그대로면 {unblock}"),
            Vec::new(),
        ),
        FailureKind::ConnectStopped => (
            "연결되지 않았습니다".into(),
            if matches!(screen, Screen::OffBlocked(..)) {
                format!("연결을 시작했지만 곧 멈췄습니다. 인터넷은 막혀 있습니다. {unblock}")
            } else {
                "연결을 시작했지만 곧 멈췄습니다. 지금은 VPN 없이 나갑니다. 다시 연결해 보세요.".to_string()
            },
            Vec::new(),
        ),
        FailureKind::Connect => match failure.lost {
            Some(Lost::Unanswered) => (
                "연결 명령의 답을 받지 못했습니다".to_string(),
                if below.connect {
                    "연결이 시작됐는지 알 수 없습니다. 조금 뒤에도 화면이 그대로면 다시 연결하세요.".into()
                } else {
                    format!("연결이 시작됐는지 알 수 없습니다.{release_instead}")
                },
                Vec::new(),
            ),
            Some(Lost::Unsent) => (
                "연결을 시작하지 못했습니다".into(),
                "서비스에 닿지 못해 연결 명령을 보내지 못했습니다.".into(),
                Vec::new(),
            ),
            None => (
                "연결을 시작하지 못했습니다".into(),
                if below.connect {
                    "다시 해 보세요.".into()
                } else {
                    format!("지금은 이 화면에서 다시 연결할 수 없습니다.{release_instead}")
                },
                Vec::new(),
            ),
        },
        FailureKind::ConnectConfig => (
            "연결을 시작하지 못했습니다".into(),
            "설정 파일을 확인한 뒤 다시 해 보세요.".into(),
            Vec::new(),
        ),
        FailureKind::ConnectNoExit => (
            "연결을 시작하지 못했습니다".into(),
            "어느 출구로 연결할지 알 수 없습니다. 상태는 그대로입니다.".to_string(),
            Vec::new(),
        ),
        // 본문은 다시 조회한 화면으로 고른다(명세 15.12절).
        FailureKind::Reconnect | FailureKind::ReconnectRefused => (
            "다시 연결하지 못했습니다".into(),
            match screen {
                Screen::Off => "해제는 끝났지만 연결을 시작하지 못했습니다. 지금은 VPN 없이 나갑니다. 다시 보호하려면 연결하세요.",
                Screen::NoConfig { .. } => "해제는 끝났지만 설정 파일을 읽지 못해 연결하지 못했습니다. 지금은 VPN 없이 나갑니다.",
                // 거부된 연결은 보낸 것이다. "보내지 않았습니다"는 버려진 예약에만 쓴다.
                _ if failure.kind == FailureKind::ReconnectRefused => "연결을 시작하지 못했습니다.",
                Screen::OffBlocked(_, Vpn::Off) if !below.connect => "VPN은 꺼졌지만 차단이 남아 있어 연결을 보내지 않았습니다. 인터넷은 막혀 있습니다. 아래에서 차단을 풀 수 있습니다.",
                Screen::OffBlocked(_, Vpn::Off) => "VPN은 꺼졌지만 차단이 남아 있어 연결을 보내지 않았습니다. 인터넷은 막혀 있습니다. 아래에서 연결하거나 차단을 푸세요.",
                Screen::OffBlocked(_, Vpn::Unknown) => "연결을 보내지 않았습니다. 인터넷은 막혀 있습니다. 아래에서 차단을 푼 뒤 다시 연결하세요.",
                Screen::Unknown(_) => "해제를 보낸 뒤 서비스가 응답하지 않아 연결을 보내지 못했습니다. 지금 보호되고 있는지 알 수 없습니다.",
                Screen::Leaving if late => "해제가 끝나지 않아 연결을 보내지 않았습니다.",
                // 표에 없는 화면에서는 무엇이 안 됐는지만 말한다.
                _ => "연결을 시작하지 못했습니다.",
            }
            .to_string(),
            Vec::new(),
        ),
        // 상태가 바뀌면 지워지는 상자라 꺼짐에서만 보인다. 스스로 다시 연결될 수 있다는 말은 접지 않는다.
        FailureKind::Untidy(cancel) => (
            format!("{}는 됐지만 정리를 마치지 못했습니다", if cancel { "취소" } else { "해제" }),
            "지금은 꺼져 있고 VPN 없이 나갑니다. 연결이 스스로 다시 시작되면 한 번 더 해제하세요. 되풀이되면 PC를 다시 시작하세요.".into(),
            Vec::new(),
        ),
        // 본문은 실패 뒤 다시 조회한 상태로 고른다(명세 15.8절).
        FailureKind::Release | FailureKind::Cancel => {
            let verb = if failure.kind == FailureKind::Cancel { "취소" } else { "해제" };
            // 막혔는지 모르는 화면에서는 다시 시작에 조건을 단다.
            let unsure = !matches!(
                screen,
                Screen::Recovering(_) | Screen::Rechecking(_) | Screen::Blocked(_) | Screen::OffBlocked(..)
            );
            match (failure.lost, screen) {
                (Some(Lost::Unanswered), _) if below.release => (
                    format!("{verb} 명령의 답을 받지 못했습니다"),
                    format!("{verb}되지 않았을 수 있습니다. 조금 뒤에도 그대로면 다시 해 보세요."),
                    vec![RETRY_BELOW_SOON, if unsure { RESTART_IF_BLOCKED } else { RESTART_SAME }, BY_HAND],
                ),
                (Some(Lost::Unanswered), _) => (
                    format!("{verb} 명령의 답을 받지 못했습니다"),
                    format!("{verb}되지 않았을 수 있습니다. 조금 뒤에도 화면이 그대로면 다시 {verb}하세요."),
                    vec![if verb == "취소" { CANCEL_SOON } else { RELEASE_SOON }, RESTART_IF_BLOCKED, BY_HAND],
                ),
                (Some(Lost::Unsent), _) => (
                    format!("{verb}하지 못했습니다"),
                    format!("서비스에 닿지 못해 {verb} 명령을 보내지 못했습니다."),
                    vec![RESTART_IF_BLOCKED, BY_HAND],
                ),
                // 막혔다고도 보호되지 않는다고도 하지 않는다. 다시 조회해 아는 것만 말한다(명세 15.15절).
                (None, Screen::Unconfigured(_, true)) => (
                    format!("{verb}하지 못했습니다"),
                    "차단은 걸려 있습니다. 잠시 뒤 다시 해 보세요.".into(),
                    vec![retry, RESTART_IF_BLOCKED, BY_HAND],
                ),
                (None, Screen::Unstated(_)) => (
                    format!("{verb}하지 못했습니다"),
                    "지금 상태는 알 수 없습니다. 잠시 뒤 다시 해 보세요.".into(),
                    vec![retry, RESTART_IF_BLOCKED, BY_HAND],
                ),
                // "그대로"라고 하지 않는다. 누른 뒤에 바뀐 상태일 수 있다(디자인 3.15).
                (None, Screen::On(_)) => (
                    format!("{verb}하지 못했습니다"),
                    "지금은 연결돼 있습니다. 다시 해 보고, 되풀이되면 PC를 다시 시작하세요.".into(),
                    Vec::new(),
                ),
                (None, Screen::Connecting(_)) => (
                    format!("{verb}하지 못했습니다"),
                    "연결을 계속 시도하고 있습니다. 다시 해 보세요.".into(),
                    Vec::new(),
                ),
                (None, _) if unsure => (
                    format!("{verb}하지 못했습니다"),
                    "다시 해 보고, 되풀이되면 PC를 다시 시작하세요.".into(),
                    Vec::new(),
                ),
                (None, _) => (
                    format!("{verb}하지 못했습니다"),
                    "잠시 뒤 다시 해 보세요.".into(),
                    vec![retry, if below.release { RESTART_SAME } else { RESTART_IF_BLOCKED }, BY_HAND],
                ),
            }
        }
        // 손 복구를 권하지 않는다(다시 시작 전에는 안전하지 않다).
        FailureKind::NotHeld(stopped) => {
            let (title, first) = match stopped {
                Stopped::Release => ("해제하지 못했습니다", "지금은 VPN을 안전하게 끌 수 없어 해제를 멈췄습니다. 다시 해 보세요."),
                Stopped::Cancel => ("취소하지 못했습니다", "지금은 VPN을 안전하게 끌 수 없어 취소를 멈췄습니다. 다시 해 보세요."),
                Stopped::ReleaseThenConnect => ("해제하지 못했습니다", "지금은 VPN을 안전하게 끌 수 없어 해제를 멈췄고, 다시 연결도 보내지 않았습니다."),
                Stopped::Connect => ("연결을 시작하지 못했습니다", "앞의 연결을 안전하게 정리할 수 없어 새로 연결하지 못했습니다."),
            };
            // 다시 시작한 뒤에는 차단됨이다. 끄려던 것이면 그 화면의 해제 버튼을, 연결하려던 것이면 다시 연결을 가리킨다.
            // 누를 연결 버튼이 없는 화면에서 멈춘 "해제 후 다시 연결"은 끄려던 것으로 친다.
            let steps = match stopped.without_connect(below) {
                Stopped::Release | Stopped::Cancel if below.release => vec![NOT_HELD_BELOW, NOT_HELD_RESTART_SAME],
                Stopped::Release | Stopped::Cancel => vec![NOT_HELD_AGAIN, NOT_HELD_RESTART],
                Stopped::Connect if !below.connect => Vec::new(),
                Stopped::ReleaseThenConnect | Stopped::Connect => vec![NOT_HELD_CONNECT, NOT_HELD_RESTART_CONNECT],
            };
            let unblock = if steps.is_empty() { release_instead } else { "" };
            (title.into(), format!("{first}{unblock}"), steps)
        }
        // 다시 시작하면 터널이 사라져 인터넷이 열릴 수 있어 그 번호 안에서 함께 말한다. 손 복구는 권하지 않는다.
        FailureKind::NotConfirmed(stopped) => {
            let (title, first) = match stopped {
                Stopped::Release => ("해제하지 못했습니다", "차단이 걸려 있는지 확인하지 못해 해제를 멈췄습니다. 잠시 뒤 다시 해 보세요."),
                Stopped::Cancel => ("취소하지 못했습니다", "차단이 걸려 있는지 확인하지 못해 취소를 멈췄습니다. 잠시 뒤 다시 해 보세요."),
                Stopped::ReleaseThenConnect => ("해제하지 못했습니다", "차단이 걸려 있는지 확인하지 못해 해제를 멈췄고, 다시 연결도 보내지 않았습니다."),
                Stopped::Connect if !below.connect => ("연결을 시작하지 못했습니다", "차단이 걸려 있는지 확인하지 못해 새로 연결하지 못했습니다."),
                Stopped::Connect => ("연결을 시작하지 못했습니다", "차단이 걸려 있는지 확인하지 못해 새로 연결하지 못했습니다. 잠시 뒤 다시 연결해 보세요."),
            };
            let steps = match stopped.without_connect(below) {
                Stopped::Release | Stopped::Cancel => vec![retry, NOT_CONFIRMED_RESTART],
                Stopped::Connect if !below.connect => Vec::new(),
                Stopped::ReleaseThenConnect | Stopped::Connect => vec![NOT_CONFIRMED_CONNECT, NOT_CONFIRMED_RESTART_CONNECT],
            };
            let unblock = if steps.is_empty() { release_instead } else { "" };
            (title.into(), format!("{first}{unblock}"), steps)
        }
        FailureKind::Busy => (
            "지금은 할 수 없습니다".into(),
            "서비스가 다른 일을 하는 중입니다. 잠시 뒤 다시 해 보세요.".to_string(),
            Vec::new(),
        ),
        FailureKind::StartDisabled => (
            "서비스를 시작하지 못했습니다".into(),
            "HomeVPN 서비스가 \"사용 안 함\"으로 설정돼 있습니다. PC를 다시 시작해도 켜지지 않습니다. 이 PC의 관리자에게 서비스를 다시 켜 달라고 하세요.".to_string(),
            Vec::new(),
        ),
        FailureKind::Start => match failure.lost {
            Some(Lost::Unanswered) => (
                "서비스가 아직 시작되지 않았습니다".into(),
                "시작을 요청했지만 서비스가 아직 실행 중이 아닙니다.".to_string(),
                vec![START_AGAIN, RESTART],
            ),
            _ => (
                "서비스를 시작하지 못했습니다".into(),
                "PC를 다시 시작하세요.".to_string(),
                Vec::new(),
            ),
        },
    };
    Notice {
        title: Some(title),
        text,
        steps: steps(&listed),
        // 자기 서비스 글이 없는 상자는 차단됨 화면의 접힌 안내가 싣던 "자세히"를 옮겨 싣는다. 그 글은 이 실패의
        // 까닭이 아니므로 머리말을 달리한다.
        detail: Some(failure.detail.as_str())
            .filter(|detail| !detail.is_empty())
            .map(|detail| format!("{SERVICE_SAID}{detail}"))
            .or(match screen {
                Screen::Blocked(active) => active.error.as_ref(),
                _ => None,
            }
            .map(|state| format!("{STATE_SAID}{state}"))),
        action: None,
        guide: None,
    }
}

fn sheets(screen: &Screen, memory: &Memory, can_pick: bool) -> Sheets {
    let from_off = memory.from_off;
    let close = |label: &str| Action {
        focus: true,
        ..action(label, "closeSheet", "pri")
    };
    let outside = "해제한 때부터 새 연결이 확인될 때까지는 VPN 없이 지금 회선으로 나갑니다.";
    // 차단을 유지한 채 출구를 바꾸는 명령이 없어, 바꾸기는 상태마다 다른 안내로 잠근다.
    let pick = can_pick.then(|| {
        let (title, text) = match screen {
            Screen::On(_) => (
                "연결된 동안에는 출구를 바꿀 수 없습니다",
                vec![
                    plain("출구를 바꾸려면 먼저 연결을 해제한 뒤 새 출구로 연결해야 합니다. "),
                    bold(outside),
                ],
            ),
            Screen::Connecting(_) => (
                "연결하는 중에는 출구를 바꿀 수 없습니다",
                vec![plain("연결이 끝나거나 취소한 뒤에 바꿀 수 있습니다.")],
            ),
            _ => (
                "출구를 바꾸려면 먼저 해제해야 합니다",
                vec![
                    plain("지금은 인터넷을 막고 있습니다. 출구를 바꾸려면 차단을 풀고(해제) 새 출구로 다시 연결해야 합니다. "),
                    bold(outside),
                    plain(" 닫은 뒤 아래의 \"보호 없이 인터넷 쓰기…\"로 해제하고, 꺼짐 화면에서 새 출구의 \"연결\"을 누르세요."),
                ],
            ),
        };
        Sheet {
            label: "출구 바꾸기".into(),
            title: title.into(),
            text,
            actions: vec![close("닫기")],
        }
    });
    // 설정 파일을 읽지 못하는 동안에는 연결을 누를 곳이 없다.
    let no_config = matches!(
        screen,
        Screen::Unconfigured(..) | Screen::OffBlocked(Config::Missing | Config::Unreadable, _)
    );
    let release = match screen {
        Screen::On(_)
        | Screen::Recovering(_)
        | Screen::Rechecking(_)
        | Screen::Blocked(_)
        | Screen::OffBlocked(..)
        | Screen::Unstated(_)
        | Screen::Unconfigured(_, true) => Some(Sheet {
            label: "해제 확인".into(),
            title: "보호를 풀고 인터넷을 쓸까요?".into(),
            text: vec![plain(format!(
                "해제하면 VPN 없이, 지금 쓰는 회선 그대로 인터넷에 나갑니다. 바깥에는 지금 회선의 주소가 보입니다. {}",
                if no_config {
                    "다시 보호하려면 설정 파일을 되돌린 뒤 연결해야 합니다."
                } else {
                    "다시 보호하려면 직접 연결을 눌러야 합니다."
                }
            ))],
            actions: vec![
                action("해제하고 쓰기", "disconnect", ""),
                close(match screen {
                    Screen::On(_) => "계속 연결",
                    // 막혀 있다고 단정하지 않는다.
                    Screen::Unconfigured(..) | Screen::Unstated(_) => "그대로 두기",
                    _ => "계속 막아 두기",
                }),
            ],
        }),
        _ => None,
    };
    let asks_cancel = match screen {
        Screen::Connecting(_) => !from_off,
        Screen::Unknown(Reach::Checking) => memory.starting,
        _ => false,
    };
    let cancel = asks_cancel.then(|| Sheet {
        label: "연결 취소 확인".into(),
        title: "연결을 취소할까요?".into(),
        text: vec![plain("지금은 취소하면 차단도 함께 풀립니다. VPN 없이, 지금 쓰는 회선 그대로 인터넷에 나가게 됩니다.")],
        actions: vec![
            action("취소하고 보호 풀기", "disconnect", ""),
            close("계속 연결"),
        ],
    });
    let quit = Sheet {
        label: "끝내기 확인".into(),
        title: "HomeVPN 앱을 끝낼까요?".into(),
        text: vec![plain(match screen {
            Screen::On(_) | Screen::Recovering(_) | Screen::Rechecking(_) => "연결과 차단은 그대로 유지됩니다. 앱을 끝내면 연결이 끊기거나 인터넷이 막혀도 알림이 오지 않습니다.",
            // 차단이 아직 걸리지 않았을 수 있어 "유지"를 말하지 않는다.
            Screen::Connecting(_) => "연결은 서비스가 계속 시도합니다. 앱을 끝내면 연결이 됐는지, 실패해 인터넷이 막혔는지 알림이 오지 않습니다.",
            Screen::Off | Screen::Unknown(_) if memory.starting => "연결은 서비스가 계속 시도합니다. 앱을 끝내면 연결이 됐는지, 실패해 인터넷이 막혔는지 알림이 오지 않습니다.",
            Screen::Blocked(_) | Screen::OffBlocked(..) => "인터넷은 계속 막혀 있습니다. 앱을 끝내도 차단은 풀리지 않습니다. 풀려면 \"계속 켜 두기\"를 누른 뒤 \"보호 없이 인터넷 쓰기…\"를 누르세요.",
            Screen::Unprotected(_) => "지금 보호되지 않고 있습니다. 앱을 끝내도 달라지지 않고, 그 뒤의 변화는 알림이 오지 않습니다.",
            Screen::Leaving => "해제는 서비스가 계속 진행합니다. 앱을 끝내면 해제가 끝났는지, 인터넷이 막힌 채 남았는지 알림이 오지 않습니다.",
            Screen::Off | Screen::NoConfig(_) | Screen::Unknown(_) | Screen::Unconfigured(..) | Screen::Unstated(_) => "앱을 끝냅니다.",
        })],
        actions: vec![action("끝내기", "quit", ""), close("계속 켜 두기")],
    };
    Sheets {
        pick,
        release,
        cancel,
        quit,
    }
}

/// 끝내기 전에 한 번 묻는 상태: 서비스가 연결을 쥐고 있다(명세 15.14절).
fn quit_asks(screen: &Screen, memory: &Memory) -> bool {
    match screen {
        // 화면이 무엇이든 서비스가 연결을 시도하고 있다.
        _ if memory.starting => true,
        Screen::Off
        | Screen::NoConfig(_)
        | Screen::Unknown(_)
        | Screen::Unconfigured(..)
        | Screen::Unstated(_) => false,
        _ => true,
    }
}

fn tray(
    screen: &Screen,
    exit: Option<&Words>,
    exit_name: Option<&str>,
    memory: &Memory,
    view: &View,
    now: u64,
) -> Tray {
    let out = exit.map_or(String::new(), |exit| format!(" · 출구: {}", exit.name));
    let cancel = matches!(&memory.leaving, Some(leaving) if leaving.cancel);
    let leave = if cancel { "취소" } else { "해제" };
    let (icon, first) = match screen {
        Screen::NoConfig(None) => ("off", "설정 파일 없음 · VPN 꺼짐".into()),
        Screen::NoConfig(Some(_)) => ("off", "설정 파일을 읽지 못함 · VPN 꺼짐".into()),
        Screen::Off | Screen::Unknown(Reach::Checking) if memory.starting => {
            ("working", "연결을 시작하는 중".into())
        }
        Screen::Off => ("off", "VPN 꺼짐".into()),
        Screen::OffBlocked(_, Vpn::Off) => ("blocked", "인터넷 막음 · VPN 꺼짐".into()),
        Screen::OffBlocked(_, Vpn::Unknown) => ("blocked", "인터넷 막음 · 출구 알 수 없음".into()),
        Screen::Connecting(_) => (
            "working",
            format!(
                "연결 중{}{out}",
                if screen.net_blocked() {
                    " · 인터넷 막힘"
                } else {
                    ""
                }
            ),
        ),
        Screen::On(active) => {
            let path = match (exit.is_some_and(|exit| exit.home), active.path) {
                (true, Some(Path::Direct)) => "(직접)",
                (true, Some(Path::Relay)) => "(중계)",
                _ => "",
            };
            ("protected", format!("연결됨{out}{path}"))
        }
        Screen::Recovering(_) => ("working", format!("복구 중 · 인터넷 막힘{out}")),
        Screen::Rechecking(_) => ("working", format!("응답 없음 · 인터넷 막힘{out}")),
        Screen::Blocked(_) => ("blocked", format!("인터넷 막음{out}")),
        Screen::Unprotected(_) => ("unprotected", format!("보호되지 않음{out}")),
        Screen::Unconfigured(_, true) => ("unknown", "연결 상태 확인 불가 · 차단 걸림".into()),
        Screen::Unconfigured(_, false) => ("unprotected", "연결 상태 확인 불가 · 차단 없음".into()),
        Screen::Unstated(_) => ("unknown", "연결 상태 확인 불가".into()),
        Screen::Leaving if late(memory, now) => ("unknown", format!("{leave}가 끝나지 않음{out}")),
        Screen::Leaving => ("working", format!("{leave}하는 중{out}")),
        Screen::Unknown(Reach::Checking) => ("unknown", "상태 확인 중".into()),
        Screen::Unknown(Reach::NotInstalled) => ("unknown", "서비스가 설치되지 않음".into()),
        Screen::Unknown(_) => (
            "unknown",
            match exit {
                Some(exit) => format!("상태 확인 불가 · 마지막으로 알려진 출구: {}", exit.name),
                None => "상태 확인 불가".into(),
            },
        ),
    };

    let mut items = vec![action("HomeVPN 열기", "open", "")];
    // 누른 뒤 답을 기다리거나 서비스가 연결을 막 받은 동안에는 연결 항목을 두지 않는다.
    let idle = view.busy.is_none() && !memory.starting;
    match screen {
        Screen::Off | Screen::OffBlocked(_, Vpn::Off) if idle => {
            let cards = view.cards.iter().flat_map(|cards| &cards.items);
            items.extend(cards.map(|card| Action {
                label: card.action.name.clone().unwrap_or_default(),
                ..card.action.clone()
            }));
        }
        // 창을 열어 해제 확인 창을 띄운다. 결과 문장은 그 창에 있다.
        Screen::On(_) => items.push(action("연결 해제…", "askRelease", "")),
        Screen::Blocked(_) if idle => {
            if let Some(exit) = exit {
                items.push(Action {
                    argument: exit_name.map(str::to_owned),
                    ..action(
                        &format!("{}{} 다시 연결", exit.full, exit.toward),
                        "connect",
                        "",
                    )
                });
            }
        }
        _ => {}
    }
    // 앱을 창 없이 켠 첫 조회에서 보게 되는 상태라 메뉴에도 둔다(명세 15.9절, 15.13절).
    if matches!(
        screen,
        Screen::OffBlocked(..) | Screen::Unconfigured(_, true) | Screen::Unstated(_)
    ) {
        items.push(action(RELEASE, "askRelease", ""));
    }

    let kept = match screen {
        Screen::On(_) => "(연결은 유지됨)",
        Screen::Recovering(_) | Screen::Rechecking(_) => "(복구는 계속됨)",
        Screen::Blocked(_) | Screen::OffBlocked(..) => "(차단은 유지됨)",
        _ => "",
    };
    let quit = if quit_asks(screen, memory) {
        action(&format!("앱 끝내기{kept}…"), "askQuit", "")
    } else {
        action("앱 끝내기", "quit", "")
    };
    Tray {
        icon,
        first,
        items,
        quit,
    }
}

/// 창을 처음 닫을 때 한 번 보내는 알림(명세 15.14절).
pub fn closed_toast() -> Toast {
    Toast {
        kind: "closed",
        title: "HomeVPN은 트레이에서 계속 실행됩니다".into(),
        text: "연결 상태가 바뀌면 알려 드립니다. 끝내려면 트레이 아이콘을 오른쪽 클릭하세요."
            .into(),
    }
}

/// 서비스 시작이 실패한 상자는 "서비스 시작" 버튼이 있는 멈춤 화면에서만 그리고 알린다. 다른 화면에서는 서비스가
/// 실행 중일 수 있어 틀린 말이 된다. 기억은 남아 멈춤으로 돌아오면 보인다.
fn drawn(failure: &Failure, screen: &Screen) -> bool {
    !matches!(
        failure.kind,
        FailureKind::Start | FailureKind::StartDisabled
    ) || matches!(screen, Screen::Unknown(Reach::Stopped))
}

/// 창이 앞에 없을 때 뜬 실패 상자를 한 번 알린다(명세 15.12절). 상자의 글은 화면을 가리키므로 제목만 옮긴다.
fn failure_toast(
    observed: &Observed,
    memory: &mut Memory,
    foreground: bool,
    now: u64,
) -> Option<Toast> {
    // 그려지지 않는 동안에는 알릴 것을 남겨 둔다.
    let screen = Screen::of(observed, memory);
    if memory
        .failure
        .as_ref()
        .is_some_and(|failure| !drawn(failure, &screen))
    {
        return None;
    }
    if !std::mem::take(&mut memory.told.failure_untold) || foreground {
        return None;
    }
    let failure = memory.failure.as_ref()?;
    // 자기 알림이 따로 있는 상자다.
    if matches!(
        failure.kind,
        FailureKind::Reconnect | FailureKind::ReconnectRefused
    ) {
        return None;
    }
    Some(Toast {
        kind: "failed",
        // 제목은 화면의 버튼에 따라 달라지지 않는다.
        title: failure_notice(
            failure,
            &Screen::raw(observed),
            late(memory, now),
            Below::default(),
        )
        .title?,
        text: "HomeVPN을 열어 내용을 확인하세요.".into(),
    })
}

/// 새로 본 것으로 보낼 알림을 고른다. 조회마다 한 번 부른다(기억을 함께 갱신한다).
/// `foreground`는 창이 보이고 초점이 있고 메인 화면일 때다. 그때는 알리지 않지만 본 것으로 친다.
pub fn toast(
    observed: &Observed,
    memory: &mut Memory,
    foreground: bool,
    now: u64,
) -> Option<Toast> {
    let Some(found) = pick_toast(observed, memory, now) else {
        return failure_toast(observed, memory, foreground, now);
    };
    // 창이 앞에 있어 보이지 않은 알림은 되풀이 제한의 시각을 찍지 않는다.
    if foreground {
        return None;
    }
    let told = &mut memory.told;
    // 되풀이 제한은 복구 중 종류에만 있다(연결됨과 복구 중을 오가는 회선).
    if found.kind == "recovering" {
        let recent = |at| now.saturating_sub(at) < TOAST_REPEAT_SECONDS;
        if told.recovering_at.is_some_and(recent) {
            return None;
        }
        told.recovering_at = Some(now);
    }
    match found.kind {
        "unknown" => {
            told.unresolved.get_or_insert(Unresolved::UnknownOnly);
        }
        "recovering" | "blocked" | "unprotected" | "late" | "notyet" => {
            told.unresolved = Some(Unresolved::Other);
        }
        _ => {}
    }
    Some(found)
}

fn off_toast(screen: &Screen) -> Option<Toast> {
    Some(Toast {
        kind: "off",
        title: "VPN이 꺼졌습니다".into(),
        text: if matches!(screen, Screen::NoConfig(_)) {
            "지금 회선 그대로 인터넷에 나갑니다. 설정 파일에 문제가 있어 다시 연결할 수 없습니다. HomeVPN을 열어 확인하세요."
        } else {
            "지금 회선 그대로 인터넷에 나갑니다. 다시 보호하려면 연결하세요."
        }
        .into(),
    })
}

fn pick_toast(observed: &Observed, memory: &mut Memory, now: u64) -> Option<Toast> {
    let screen = Screen::raw(observed);
    // 다시 연결을 누른 사람은 보호가 돌아올 것으로 여긴다. 꺼짐의 알림은 해제 때 삼켰으므로 여기서 낸다.
    if std::mem::take(&mut memory.told.reconnect_refused)
        && matches!(screen, Screen::Off | Screen::NoConfig(_))
    {
        return off_toast(&screen);
    }
    let made = |kind, title: &str, text: String| {
        Some(Toast {
            kind,
            title: title.into(),
            text,
        })
    };
    if std::mem::take(&mut memory.told.connect_not_yet) && matches!(screen, Screen::Blocked(_)) {
        return made(
            "notyet",
            "아직 연결되지 않았습니다",
            "연결을 시작했지만 인터넷은 막혀 있습니다. 조금 뒤에도 그대로면 다시 연결하거나 해제해야 풀립니다.".into(),
        );
    }
    if std::mem::take(&mut memory.told.connect_stopped) {
        match screen {
            Screen::Off => {
                return made(
                    "stopped",
                    "연결되지 않았습니다",
                    "연결을 시작했지만 곧 멈췄습니다. 지금은 VPN 없이 나갑니다. HomeVPN을 열어 다시 연결하세요.".into(),
                )
            }
            // 막힌 꺼짐으로 돌아왔다. 단계는 그대로여도 막힌 꺼짐의 알림을 다시 낸다(명세 15.12절).
            Screen::OffBlocked(..) => memory.told.stage = None,
            _ => {}
        }
    }
    if let Screen::Unknown(reach) = screen {
        let lasted = memory
            .unreachable_since
            .is_some_and(|(since, _)| now.saturating_sub(since) >= UNKNOWN_TOAST_SECONDS);
        // 화면과 트레이가 아직 "확인하는 중"이면 기다린다. 알림이 화면보다 먼저 나가지 않게 한다.
        if !lasted || reach == Reach::Checking || memory.told.unknown {
            return None;
        }
        memory.told.unknown = true;
        let first = if reach == Reach::NotInstalled {
            "서비스가 설치돼 있지 않습니다."
        } else {
            "서비스가 응답하지 않습니다."
        };
        return made(
            "unknown",
            "HomeVPN의 상태를 확인할 수 없습니다",
            format!("{first} 지금 보호되고 있는지 알 수 없습니다."),
        );
    }
    // 설정 파일을 읽지 못하고 차단만 확인된 동안과 서비스가 상태를 주지 못하는 동안은
    // 확인 불가처럼 다룬다(명세 15.15절, 15.16절).
    if !matches!(screen, Screen::Unconfigured(_, true) | Screen::Unstated(_)) {
        memory.told.unconfigured_since = None;
    } else {
        let since = *memory.told.unconfigured_since.get_or_insert(now);
        if now.saturating_sub(since) < UNKNOWN_TOAST_SECONDS || memory.told.unknown {
            return None;
        }
        memory.told.unknown = true;
        return made(
            "unknown",
            "HomeVPN의 상태를 확인할 수 없습니다",
            if matches!(screen, Screen::Unstated(_)) {
                "서비스가 상태를 확인하지 못했습니다. 지금 보호되고 있는지 알 수 없습니다."
            } else {
                "설정 파일을 읽지 못했습니다. 지금 보호되고 있는지 알 수 없습니다."
            }
            .into(),
        );
    }
    let stage = if matches!(screen, Screen::Leaving) && late(memory, now) {
        "leaving-late"
    } else {
        screen.name()
    };
    let exit = screen
        .active()
        .map(|active| known_words(memory, &active.exit));
    let cancel = matches!(&memory.leaving, Some(leaving) if leaving.cancel);
    let dropped =
        matches!(&memory.failure, Some(failure) if failure.kind == FailureKind::Reconnect);
    // 맡긴 취소를 기다리는 동안에는 단계가 바뀌어도(연결 중이 보여도) 이 앱의 해제다.
    let releasing = memory.busy.as_ref().is_some_and(|busy| busy.release);
    let told = &mut memory.told;
    told.unknown = false;
    let before = told.stage.replace(stage);
    // 풀린 것으로 치는 상태를 보면 알림을 내든 안 내든 표시를 지운다.
    let unresolved = match screen {
        Screen::On(_) | Screen::Off | Screen::NoConfig(_) => told.unresolved.take(),
        _ => None,
    };
    // 연결됨 → 확인 불가(알림) → 연결됨은 상태가 같아도 알린다.
    if before == Some(stage) && unresolved.is_none() {
        return None;
    }
    let own_release = told.own_release;
    // 해제하는 중을 거쳐 꺼졌으면 그 앞의 상태로 가른다. 조회 시점에 따라 해제하는 중을 못 볼 수도 있다.
    let leaving = |stage| matches!(stage, Some("leaving" | "leaving-late"));
    // 같은 상태로 다시 온 것(확인 불가를 거친 연결됨)은 진행 중인 이 앱의 해제를 잊지 않는다.
    if before != Some(stage) {
        told.own_release &= stage == "leaving" || releasing;
        if !leaving(before) {
            told.before_leaving = before;
        }
    }
    let origin = if leaving(before) {
        told.before_leaving
    } else {
        before
    };

    let full = exit.as_ref().map_or("출구", |exit| exit.full.as_str());
    let unlock = "다시 연결하거나 해제해야 풀립니다.";
    match screen {
        Screen::Blocked(_) => {
            let exit = exit.as_ref()?;
            made(
                "blocked",
                if before == Some("connecting") {
                    "연결하지 못해 인터넷을 막았습니다"
                } else {
                    "보호를 위해 인터넷을 막았습니다"
                },
                match before {
                    Some("recovering") => format!("{full}에 다시 잇지 못했습니다. {unlock}"),
                    Some("connecting") => format!("{full}에 연결하지 못했습니다. {unlock}"),
                    Some("on" | "rechecking") => {
                        format!("{full}{}의 연결이 확인되지 않습니다. {unlock}", exit.with)
                    }
                    _ => unlock.into(),
                },
            )
        }
        // 복구를 기다리는 구간과 복구 중은 같은 종류다. 이어서 복구 중이 되어도 다시 알리지 않는다(명세 15.9절).
        Screen::Rechecking(_) => made(
            "recovering",
            "연결을 다시 확인하는 중",
            format!(
                "{full}{} 응답하지 않습니다. 스스로 다시 잇는지 지켜보고 있습니다.",
                exit.as_ref()?.subject
            ),
        ),
        Screen::Recovering(_) if before != Some("rechecking") => made(
            "recovering",
            "다시 연결하는 중",
            format!("회선이 끊겨 {full}{} 다시 잇고 있습니다.", exit.as_ref()?.toward),
        ),
        // 누가 연결을 시작했는지는 가리지 않는다.
        Screen::On(active) if unresolved.is_some() => {
            let path = match (exit.as_ref()?.home, active.path) {
                (true, Some(Path::Relay)) => " · 중계 연결",
                (true, _) => " · 직접 연결",
                _ => "",
            };
            made(
                "reconnected",
                if unresolved == Some(Unresolved::UnknownOnly) {
                    "연결이 확인됐습니다"
                } else {
                    "다시 연결됨"
                },
                format!("{full}{path}. 인터넷을 쓸 수 있습니다."),
            )
        }
        Screen::Unprotected(_) | Screen::Unconfigured(_, false) => made(
            "unprotected",
            "보호되지 않고 있습니다",
            "차단 규칙이 사라졌습니다. 인터넷이 VPN 밖으로 나갈 수 있습니다.".into(),
        ),
        Screen::OffBlocked(_, vpn) => made(
            "blocked",
            "HomeVPN이 인터넷을 막고 있습니다",
            match vpn {
                Vpn::Off => "VPN은 꺼져 있는데 차단이 남아 있습니다. HomeVPN을 열어 연결하거나 해제하세요.",
                Vpn::Unknown => "어느 출구에 연결돼 있었는지 알 수 없습니다. HomeVPN을 열어 차단을 푼 뒤 다시 연결하세요.",
            }
            .into(),
        ),
        // 설정 파일이 없어도 꺼진 것은 같다.
        Screen::Off | Screen::NoConfig(_) => {
            // 이 앱이 보낸 해제가 기다리던 대로 끝난 것은 알리지 않는다. 기다리기를 그만둔 뒤에 끝났거나
            // "해제 후 다시 연결"의 연결이 버려졌으면 사용자가 바란 결과가 아니라서 알린다.
            if own_release && before != Some("leaving-late") && !dropped {
                return None;
            }
            let off = || off_toast(&screen);
            match origin {
                // VPN은 그 전에도 꺼져 있었다. 달라진 것은 차단이다(명세 15.9절).
                Some("offblocked") => made(
                    "off",
                    "인터넷 차단이 풀렸습니다",
                    if matches!(screen, Screen::NoConfig(_)) {
                        "VPN 없이 지금 회선 그대로 인터넷에 나갑니다. 설정 파일에 문제가 있어 연결할 수 없습니다. HomeVPN을 열어 확인하세요."
                    } else {
                        "VPN 없이 지금 회선 그대로 인터넷에 나갑니다. 다시 보호하려면 연결하세요."
                    }
                    .into(),
                ),
                // 보호되지 않음에서 꺼진 것은 알리지 않는다(보호가 없다고 이미 알렸다).
                Some(
                    "connecting" | "on" | "recovering" | "rechecking" | "blocked"
                    | "blockedunknown",
                ) => off(),
                // 앱을 켰을 때 이미 해제하는 중이었다. 무엇이 꺼지는지 모르지만 꺼진 것은 알린다.
                None if leaving(before) => off(),
                // "해제 후 다시 연결"은 보호되지 않음에서 누른다. 연결이 버려져 꺼진 채 남은 것은 알린다(명세 15.12절).
                Some("unprotected" | "unconfigured-open") if dropped => off(),
                _ => None,
            }
        }
        Screen::Leaving if stage == "leaving-late" => made(
            "late",
            if cancel {
                "취소가 끝나지 않았습니다"
            } else {
                "해제가 끝나지 않았습니다"
            },
            "인터넷이 막힌 채일 수 있습니다. HomeVPN을 열어 확인하세요.".into(),
        ),
        _ => None,
    }
}

fn detail(screen: &Screen, exit: Option<&Words>, now: u64) -> Detail {
    let active = screen.active();
    let on = matches!(screen, Screen::On(_));
    let home = exit.is_some_and(|exit| exit.home);
    let relay = home && active.is_some_and(|active| active.path == Some(Path::Relay));
    // 연결됨도 막힘도 아닌 상태가 쓰는 말: (경로 그림의 표시, 주소 칸).
    let (loose_mark, loose_address) = match screen {
        Screen::NoConfig(_) | Screen::Off => ("VPN 꺼짐", "지금 회선의 주소(VPN 꺼짐)"),
        Screen::Unprotected(_) => ("보호 안 됨", "VPN 밖으로 나갈 수 있음"),
        Screen::Unknown(_) | Screen::Unconfigured(_, true) | Screen::Unstated(_) => {
            ("알 수 없음", "알 수 없음")
        }
        Screen::Unconfigured(_, false) => ("알 수 없음", "VPN 밖으로 나갈 수 있음"),
        Screen::Leaving => ("해제하는 중", "해제하는 중"),
        Screen::OffBlocked(_, Vpn::Off) => ("인터넷 막음 · VPN 꺼짐", ""),
        Screen::OffBlocked(_, Vpn::Unknown) => ("인터넷 막음 · 출구 알 수 없음", ""),
        _ => ("", ""),
    };

    let route = exit.map(|exit| {
        let trying = screen.trying();
        let first = if on {
            "ok"
        } else if trying {
            "try"
        } else if screen.net_blocked() {
            "cut"
        } else {
            "idle"
        };
        let mark = |connected: &'static str| {
            if on {
                connected
            } else if trying {
                ""
            } else if screen.net_blocked() {
                "막음"
            } else {
                loose_mark
            }
        };
        let rest = Link {
            kind: if on { "ok" } else { "idle" },
            mark: "",
        };
        let pc = Node {
            icon: "pc",
            label: "이 PC".into(),
            ..Node::default()
        };
        let exit_node = Node {
            icon: exit.icon,
            label: exit.node.clone(),
            note: "출구",
            exit: true,
            via: false,
        };
        let internet = Node {
            icon: "globe",
            label: "인터넷".into(),
            ..Node::default()
        };
        let (nodes, links) = if relay {
            let via = Node {
                icon: "relay",
                label: "중계 서버".into(),
                note: "전달만",
                exit: false,
                via: true,
            };
            let second = Link {
                kind: if trying { "try" } else { rest.kind },
                mark: if on { "암호화" } else { "" },
            };
            (
                vec![pc, via, exit_node, internet],
                vec![
                    Link {
                        kind: first,
                        mark: mark("암호화"),
                    },
                    second,
                    rest,
                ],
            )
        } else {
            (
                vec![pc, exit_node, internet],
                vec![
                    Link {
                        kind: first,
                        mark: mark(if home { "직접" } else { "" }),
                    },
                    rest,
                ],
            )
        };
        Route {
            label: format!(
                "경로: {}",
                nodes
                    .iter()
                    .map(|node| node.label.as_str())
                    .collect::<Vec<_>>()
                    .join(" → ")
            ),
            nodes,
            links,
        }
    });

    let mut connection = vec![row(
        "출구",
        match exit {
            None => "-".to_string(),
            Some(exit) if matches!(screen, Screen::Unknown(_)) => {
                format!("{} (마지막으로 알려진 출구)", exit.name)
            }
            Some(exit) => format!("{} · {}", exit.name, exit.description),
        },
    )];
    let path = match active.and_then(|active| active.path) {
        Some(Path::Relay) if on => "중계",
        Some(Path::Direct) if on => "직접",
        _ => "-",
    };
    connection.push(row("경로", path));
    connection.push(row(
        "바깥에서 보이는 주소",
        if on {
            MISSING
        } else if screen.net_blocked() {
            "없음(막힘)"
        } else {
            loose_address
        },
    ));
    connection.push(row("연결 시간", if on { MISSING } else { "-" }));
    connection.push(row(
        "마지막 확인",
        match (screen, active.and_then(|active| active.last_checked_unix)) {
            (Screen::Unknown(Reach::Checking), _) => "확인 중".to_string(),
            (Screen::Unknown(_), _) => "서비스 응답 없음".to_string(),
            (Screen::On(_), Some(checked)) => ago(now.saturating_sub(checked)),
            (Screen::On(_), None) => MISSING.to_string(),
            _ => "-".to_string(),
        },
    ));
    let mut sections = vec![Section {
        title: "연결".into(),
        rows: connection,
        caption: None,
    }];
    let quality = Section {
        title: "품질".into(),
        rows: vec![Row {
            muted: true,
            ..row("지연 · 지터 · 손실률", "측정 기능 준비 중")
        }],
        caption: None,
    };
    if home {
        let used = match (on, relay, active.and_then(|active| active.relay_bytes)) {
            (false, _, _) => "-".to_string(),
            (true, false, _) => "쓰지 않음".to_string(),
            (true, true, Some(bytes)) => amount(bytes),
            (true, true, None) => MISSING.to_string(),
        };
        let relay_section = Section {
            title: "중계".into(),
            rows: vec![row("이 연결에서 쓴 양", used), row("이번 달 합계", MISSING)],
            caption: Some(
                "한도를 다 쓰면 중계만 멈춥니다. 직접 연결과 서울 출구는 계속 됩니다.".into(),
            ),
        };
        // 중계로 연결됐으면 중계 구역이 품질보다 위다.
        if relay {
            sections.extend([relay_section, quality]);
        } else {
            sections.extend([quality, relay_section]);
        }
    } else {
        sections.push(quality);
    }

    Detail {
        caption: route.is_some().then(|| {
            format!(
                "굵은 테두리가 출구입니다. {}",
                if relay {
                    "중계 서버는 암호화된 내용을 전달만 하고 볼 수 없습니다. 출구는 집 그대로입니다."
                } else if home {
                    "경로가 직접에서 중계로 바뀌어도 출구는 집 그대로입니다."
                } else {
                    "서울 출구는 중계를 쓰지 않습니다."
                }
            )
        }),
        route_note: (route.is_none() && !loose_mark.is_empty()).then_some(loose_mark),
        route,
        sections,
    }
}

fn settings(memory: &Memory) -> Vec<Section> {
    let autostart = Row {
        toggle: Some(Toggle {
            act: "toggleAutostart",
            on: memory.autostart,
            failed: memory.autostart_failed.map(|wanted| {
                if wanted {
                    "등록하지 못했습니다"
                } else {
                    "끄지 못했습니다. Windows를 시작하면 계속 실행됩니다."
                }
            }),
        }),
        ..row(
            "Windows 시작 시 실행",
            "트레이에서 조용히 시작합니다. 연결은 직접 눌러야 시작됩니다.",
        )
    };
    vec![
        Section {
            title: "일반".into(),
            rows: vec![
                autostart,
                row("색", "Windows의 밝게/어둡게 설정을 따릅니다."),
            ],
            caption: None,
        },
        Section {
            title: "차단".into(),
            rows: Vec::new(),
            caption: Some("연결이 끊기거나 확인되지 않으면 인터넷을 막습니다. PC를 다시 켜도 유지됩니다. 이 동작은 끌 수 없습니다.".into()),
        },
        Section {
            title: "보호 한계".into(),
            rows: Vec::new(),
            caption: Some("WSL2, Hyper-V 가상 머신(Windows Sandbox 포함), 이 PC의 인터넷 공유를 쓰는 다른 기기의 트래픽은 보호를 확인하지 못했습니다. 쓰고 있다면 HomeVPN이 막아 준다고 보지 마세요.".into()),
        },
        Section {
            title: "정보".into(),
            rows: [row(concat!("HomeVPN ", env!("CARGO_PKG_VERSION")), "시험판")]
                .into_iter()
                .chain(memory.guide.then(|| Row {
                    guide: Some(guide("열기", "", memory)),
                    ..row(GUIDE, "설치 절차와 손 복구 절차가 들어 있습니다.")
                }))
                .collect(),
            caption: None,
        },
    ]
}

/// 지난 시간(명세 15.3절). 내림한다. 시계가 어긋나 미래 시각이 와도 "방금"이다(부르는 쪽이 0으로 준다).
fn ago(seconds: u64) -> String {
    match seconds {
        0..=4 => "방금".into(),
        5..=59 => format!("{seconds}초 전"),
        60..=3599 => format!("{}분 전", seconds / 60),
        3600..=86399 => format!("{}시간 전", seconds / 3600),
        _ => format!("{}일 전", seconds / 86400),
    }
}

/// 중계로 쓴 양(명세 15.3절). 1000 단위. 반올림한 뒤에 자릿수와 단위를 고른다:
/// 100 미만은 소수 한 자리(끝의 .0은 뺀다), 100 이상은 정수, 1000이 되면 윗 단위.
fn amount(bytes: u64) -> String {
    if bytes < 1000 {
        return "1KB 미만".into();
    }
    let show = |size: u64, unit: &str, largest: bool| {
        let tenths = (bytes.saturating_mul(10) + size / 2) / size;
        let whole = (bytes.saturating_add(size / 2)) / size;
        if tenths < 1000 && !tenths.is_multiple_of(10) {
            Some(format!("{}.{}{unit}", tenths / 10, tenths % 10))
        } else if tenths < 1000 {
            Some(format!("{}{unit}", tenths / 10))
        } else {
            (whole < 1000 || largest).then(|| format!("{whole}{unit}"))
        }
    };
    show(1_000, "KB", false)
        .or_else(|| show(1_000_000, "MB", false))
        .or_else(|| show(1_000_000_000, "GB", true))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::Leaving;
    use crate::service::Exit;

    const NOW: u64 = 1_800_000_000;
    /// 명세 0.2절의 표. 표가 새로 나오면 이 파일만 바꾼다.
    const MATRIX: &str = include_str!("../tests/matrix8-first-r8.md");

    fn memory() -> Memory {
        Memory {
            exits: vec![
                Exit {
                    name: "home".into(),
                    kind: Some(Kind::Home),
                },
                Exit {
                    name: "seoul".into(),
                    kind: Some(Kind::Cloud),
                },
            ],
            // 표는 출구를 아는 앱을 가정한다(프로토타입의 처음 출구가 집이다).
            last_exit: Some("home".into()),
            ..Memory::default()
        }
    }

    fn active(exit: &str, state: ActiveState) -> Active {
        Active {
            exit: exit.into(),
            state,
            path: Some(Path::Direct),
            killswitch_active: true,
            awaiting_recovery: false,
            last_checked_unix: (state == ActiveState::Connected).then_some(NOW - 12),
            error: (state == ActiveState::Blocked).then(|| "서비스 문장".into()),
            relay_bytes: None,
        }
    }

    fn pending(exit: &str, cancel: bool, open: bool, since: u64) -> (Observed, Memory) {
        let memory = Memory {
            last_exit: Some(exit.into()),
            leaving: Some(Leaving {
                cancel,
                open,
                since,
                waited_start: false,
            }),
            ..memory()
        };
        (Observed::Pending, memory)
    }

    /// 표의 한 행을 만드는 입력: 서비스가 알린 것과 앱의 기억.
    fn input(name: &str) -> (Observed, Memory) {
        let from = |active: Active| (Observed::Active(active), memory());
        match name {
            "설정 파일 없음" => (Observed::NoConfig { unreadable: None }, memory()),
            "서비스가 답하지만 상태를 주지 못함(status 실패, kind 없음)" => {
                (Observed::Unstated("차단을 확인하지 못함".into()), memory())
            }
            "꺼짐" => (Observed::Off, memory()),
            "연결 중(꺼짐에서 시작)" => (
                Observed::Active(active("home", ActiveState::Connecting)),
                Memory {
                    from_off: true,
                    ..memory()
                },
            ),
            "연결 중(그 밖에서 시작)" => from(active("home", ActiveState::Connecting)),
            "연결됨(집, 직접)" => from(active("home", ActiveState::Connected)),
            "연결됨(집, 중계)" => from(Active {
                path: Some(Path::Relay),
                ..active("home", ActiveState::Connected)
            }),
            "연결됨(서울)" => from(active("seoul", ActiveState::Connected)),
            "복구 중(집)" => from(active("home", ActiveState::Recovering)),
            "차단됨(집)" => from(active("home", ActiveState::Blocked)),
            "차단됨(서울, 터널 응답 없음 포함)" => {
                from(active("seoul", ActiveState::Blocked))
            }
            "취소하는 중(서울)" => pending("seoul", true, false, NOW),
            "해제하는 중" => pending("home", false, false, NOW),
            "해제하는 중(차단이 없던 때)" => pending("home", false, true, NOW),
            "해제가 끝나지 않음" => pending("home", false, false, NOW - 3600),
            "보호되지 않음" => from(Active {
                killswitch_active: false,
                ..active("home", ActiveState::Connected)
            }),
            "확인 불가(서비스 멈춤)" => (Observed::Unreachable(Reach::Stopped), memory()),
            "확인 불가(떠 있는데 응답 없음)" => {
                (Observed::Unreachable(Reach::Hung), memory())
            }
            "확인 불가(판정 대기: 서비스가 뜨는 중, 앱을 켠 뒤 첫 답 전)" => {
                (Observed::Unreachable(Reach::Checking), memory())
            }
            "확인 불가(서비스가 설치되지 않음)" => {
                (Observed::Unreachable(Reach::NotInstalled), memory())
            }
            "꺼짐인데 막혀 있음(DISCONNECTED + killswitch_active true)" => {
                (Observed::OffBlocked(Config::Listed, Vpn::Off), memory())
            }
            "차단됨인데 출구를 모름(BLOCKED, 출구 없음: 상태 파일을 읽지 못함)" => {
                (Observed::OffBlocked(Config::Listed, Vpn::Unknown), memory())
            }
            "차단됨이지만 스스로 복구를 기다리는 구간(서비스의 값이 참, 집)" => {
                from(Active {
                    awaiting_recovery: true,
                    ..active("home", ActiveState::Blocked)
                })
            }
            "꺼짐인데 막혀 있음(설정 파일이 없거나 읽지 못함)" => (
                Observed::OffBlocked(Config::Missing, Vpn::Off),
                Memory {
                    exits: Vec::new(),
                    ..memory()
                },
            ),
            "설정 파일을 읽지 못함(차단 있음, 연결 프로세스 있음)" => {
                (unconfigured(true), memory())
            }
            "설정 파일을 읽지 못함(차단 없음, 연결 프로세스 있음)" => {
                (unconfigured(false), memory())
            }
            other => panic!("표에 입력을 정하지 않은 행이 있다: {other}"),
        }
    }

    fn unconfigured(killswitch_active: bool) -> Observed {
        Observed::Unconfigured {
            unreadable: None,
            killswitch_active,
        }
    }

    fn text(spans: &[Span]) -> String {
        spans.iter().map(|span| span.text.as_str()).collect()
    }

    // 아래 넷은 프로토타입이 화면에서 표의 칸을 뽑는 방식(cellText)과 같은 자리의 글을 같은 순서로 잇는다.
    fn main_cell(view: &View) -> String {
        let exit_row = view.exit_row.as_ref();
        let pick = exit_row.is_some_and(|exit_row| exit_row.pick.is_some());
        let last_known = exit_row
            .filter(|exit_row| exit_row.title.starts_with("마지막으로 알려진 출구"))
            .map(|exit_row| format!(" / {}", exit_row.title))
            .unwrap_or_default();
        let buttons: Vec<&str> = view
            .firewall
            .iter()
            .filter_map(|notice| notice.action.as_ref())
            .chain(&view.detail_link)
            .chain(
                view.cards
                    .iter()
                    .flat_map(|cards| &cards.items)
                    .map(|card| &card.action),
            )
            .chain(&view.actions)
            .map(|action| action.label.as_str())
            .collect();
        format!(
            "{} / {} / {}{last_known} / 버튼: {}",
            view.title,
            view.band,
            if pick {
                "바꾸기 있음"
            } else {
                "바꾸기 없음"
            },
            if buttons.is_empty() {
                "없음".to_string()
            } else {
                buttons.join(", ")
            }
        )
    }

    fn detail_cell(view: &View) -> String {
        let value = |label: &str| {
            view.detail
                .sections
                .iter()
                .flat_map(|section| &section.rows)
                .find(|row| row.label == label)
                .map(|row| row.value.clone())
                .unwrap_or_default()
        };
        let mark = match &view.detail.route {
            // 그림 자리에 "알 수 없음"만 적는 화면(명세 15.15절).
            None if view.detail.route_note == Some("알 수 없음") => "알 수 없음",
            None => "그리지 않음(출구를 모름)",
            Some(route) => match route.links[0].mark {
                "" => "(글자 없음)",
                mark => mark,
            },
        };
        format!(
            "주소: {} / 그림의 첫 구간: {mark} / 마지막 확인: {}",
            value("바깥에서 보이는 주소"),
            value("마지막 확인")
        )
    }

    fn settings_cell(view: &View) -> String {
        let titles: Vec<&str> = view
            .settings
            .iter()
            .map(|section| section.title.as_str())
            .collect();
        format!("구역: {}", titles.join(", "))
    }

    fn pick_cell(view: &View) -> String {
        match &view.sheets.pick {
            Some(sheet) => format!("{} — {}", sheet.title, text(&sheet.text)),
            None => "(시트 없음. 바꾸기 버튼도 없음)".into(),
        }
    }

    const BUTTON_NAMES: [&str; 5] = [RELEASE, "서비스 시작", "다시 확인", "연결", "계속 켜 두기"];

    fn quoted_names(value: &serde_json::Value, names: &mut Vec<String>) {
        match value {
            serde_json::Value::String(text) => {
                names.extend(text.split('"').skip(1).step_by(2).map(String::from))
            }
            serde_json::Value::Array(items) => {
                items.iter().for_each(|item| quoted_names(item, names))
            }
            serde_json::Value::Object(fields) => {
                fields.values().for_each(|field| quoted_names(field, names))
            }
            _ => {}
        }
    }

    /// 머리 줄과 구분 줄을 뺀 표의 줄.
    fn matrix_rows() -> impl Iterator<Item = &'static str> {
        MATRIX.lines().filter(|line| {
            line.starts_with('|') && !line.starts_with("| 상태") && !line.starts_with("|---")
        })
    }

    #[test]
    fn 시작_시_실행의_스위치는_실제_값과_실패한_쪽의_문장을_보인다() {
        for (on, failed, line) in [
            (false, None, None),
            (true, None, None),
            (false, Some(true), Some("등록하지 못했습니다")),
            (
                true,
                Some(false),
                Some("끄지 못했습니다. Windows를 시작하면 계속 실행됩니다."),
            ),
        ] {
            let memory = Memory {
                autostart: on,
                autostart_failed: failed,
                ..memory()
            };
            let row = settings(&memory)[0].rows[0].clone();
            assert_eq!(row.label, "Windows 시작 시 실행");
            let toggle = row.toggle.unwrap();
            assert_eq!(
                (toggle.act, toggle.on, toggle.failed),
                ("toggleAutostart", on, line)
            );
        }
    }

    /// 화면 값에서 설명서 버튼이 있는 자리들.
    fn guides(view: &View) -> Vec<&'static str> {
        let in_notice =
            |notice: &Option<Notice>| matches!(notice, Some(notice) if notice.guide.is_some());
        [
            ("실패 상자", in_notice(&view.failure)),
            ("안내 상자", in_notice(&view.todo)),
            ("방화벽 안내", in_notice(&view.firewall)),
            ("띠 아래", view.guide.is_some()),
        ]
        .into_iter()
        .filter_map(|(place, shown)| shown.then_some(place))
        .collect()
    }

    fn release_failure() -> Option<Failure> {
        Some(Failure {
            kind: FailureKind::Release,
            detail: String::new(),
            lost: None,
        })
    }

    #[test]
    fn 설명서를_가리키는_글이_있는_화면에만_여는_버튼이_하나_있다() {
        let missing = Observed::OffBlocked(Config::Missing, Vpn::Off);
        let blocked = Observed::Active(active("home", ActiveState::Blocked));
        for (observed, failure, expected) in [
            (
                Observed::NoConfig { unreadable: None },
                None,
                &["띠 아래"][..],
            ),
            (
                Observed::NoConfig {
                    unreadable: Some("3번째 줄".into()),
                },
                None,
                &["띠 아래"],
            ),
            (missing.clone(), None, &["안내 상자"]),
            // 안내 상자도 남아 있고 둘 다 설명서를 가리킨다.
            (missing, release_failure(), &["실패 상자"]),
            (
                Observed::Unreachable(Reach::NotInstalled),
                None,
                &["안내 상자"],
            ),
            // 접힌 번호 목록만 가리킨다.
            (Observed::Unreachable(Reach::Stopped), None, &["안내 상자"]),
            (Observed::Unreachable(Reach::Hung), None, &["안내 상자"]),
            (Observed::Unreachable(Reach::Checking), None, &[]),
            (Observed::Off, None, &[]),
            (blocked.clone(), None, &[]),
            (blocked, release_failure(), &["실패 상자"]),
        ] {
            let mut memory = Memory {
                guide: true,
                failure,
                ..memory()
            };
            let shown = view(&observed, &memory, NOW);
            assert_eq!(guides(&shown), expected, "{observed:?}");
            // 파일이 없으면 글은 그대로 두고 버튼만 없다.
            memory.guide = false;
            let hidden = view(&observed, &memory, NOW);
            assert!(guides(&hidden).is_empty(), "{observed:?}");
            assert!(!serde_json::to_string(&hidden).unwrap().contains(OPEN_GUIDE));
        }
    }

    #[test]
    fn 명세의_모든_화면에서_설명서_버튼은_글을_따라간다() {
        for row in matrix_rows().map(|line| line.split('|').nth(1).unwrap().trim()) {
            let (observed, mut memory) = input(row);
            memory.guide = true;
            let view = view(&observed, &memory, NOW);
            let boxes = [&view.failure, &view.todo, &view.firewall];
            let said = serde_json::to_string(&(boxes, &view.sub))
                .unwrap()
                .replace(OPEN_GUIDE, "")
                .contains(GUIDE);
            assert_eq!(guides(&view).len(), usize::from(said), "{row}");
        }
    }

    #[test]
    fn 설명서를_여는_버튼은_명령을_기다려도_막히지_않고_열지_못하면_한_줄이_붙는다() {
        let observed = Observed::OffBlocked(Config::Missing, Vpn::Off);
        let mut memory = Memory {
            guide: true,
            ..memory()
        };
        memory.pressed("connect", Some("home".into()), Some(&observed), NOW);
        let waiting = view(&observed, &memory, NOW);
        assert!(waiting.actions.iter().any(|action| action.disabled));
        let button = waiting.todo.unwrap().guide.unwrap();
        assert_eq!(
            (
                button.action.label.as_str(),
                button.action.act,
                button.action.disabled
            ),
            (OPEN_GUIDE, "openGuide", false)
        );
        assert_eq!(button.failed, None);

        memory.guide_failed = true;
        let line = Some("열지 못했습니다. 설치 폴더를 보세요.");
        let failed = view(&observed, &memory, NOW);
        assert_eq!(failed.todo.unwrap().guide.unwrap().failed, line);
        let about = failed.settings.last().unwrap();
        assert_eq!(about.title, "정보");
        let button = about.rows[1].guide.as_ref().unwrap();
        assert_eq!(about.rows[1].label, GUIDE);
        assert_eq!(
            (
                button.action.label.as_str(),
                button.action.name.as_deref(),
                button.failed
            ),
            ("열기", Some(OPEN_GUIDE), line)
        );
        memory.guide = false;
        assert_eq!(settings(&memory).last().unwrap().rows.len(), 1);
    }

    #[test]
    fn 꺼짐인데_막혀_있을_때_해제를_누르면_해제하는_중이다() {
        let mut memory = memory();
        let blocked_off = Observed::OffBlocked(Config::Listed, Vpn::Off);
        memory.pressed_disconnect(&blocked_off, NOW);
        let view = view(&blocked_off, &memory, NOW);
        assert_eq!(view.title, "해제하는 중");
        assert_eq!(view.band, "차단을 푸는 중 · 풀리면 VPN 없이 나가게 됩니다");
    }

    #[test]
    fn 다른_곳에서_시작한_연결을_서비스가_막_받았으면_연결_버튼만_막는다() {
        let waiting = Memory {
            starting: true,
            ..memory()
        };
        let off = view(&Observed::Off, &waiting, NOW);
        assert_eq!(off.band, "연결을 시작하는 중 · 곧 인터넷을 막습니다");
        assert_eq!(off.band_short, "연결을 시작하는 중");
        assert!(off.sub.is_empty());
        let lost = Observed::OffBlocked(Config::Listed, Vpn::Unknown);
        assert!(text(&view(&lost, &memory(), NOW).sub).starts_with("어느 출구에"));
        assert!(off
            .cards
            .unwrap()
            .items
            .iter()
            .all(|card| card.action.disabled));
        assert_eq!(off.hint.as_deref(), Some(WAITING));
        let blocked = Observed::Active(active("home", ActiveState::Blocked));
        let disabled: Vec<bool> = view(&blocked, &waiting, NOW)
            .actions
            .iter()
            .map(|action| action.disabled)
            .collect();
        assert_eq!(disabled, [true, false]);
    }

    #[test]
    fn 명세_0_2절의_표와_칸마다_같다() {
        let rows: Vec<Vec<&str>> = matrix_rows()
            .map(|line| line.trim_matches('|').split(" | ").map(str::trim).collect())
            .collect();
        assert_eq!(rows.len(), 26, "표의 행 수");
        let mut checked = 0;
        for cells in rows {
            assert_eq!(cells.len(), 5, "칸 수: {}", cells[0]);
            let (observed, memory) = input(cells[0]);
            let view = view(&observed, &memory, NOW);
            // 바꾸기 버튼이 있는 화면에만 안내 창이 있어야 한다.
            assert_eq!(
                view.sheets.pick.is_some(),
                view.exit_row.as_ref().is_some_and(|row| row.pick.is_some()),
                "{}",
                cells[0]
            );
            let made = [
                main_cell(&view),
                detail_cell(&view),
                settings_cell(&view),
                pick_cell(&view),
            ];
            for (made, expected) in made.iter().zip(&cells[1..]) {
                assert_eq!(made, expected, "{}", cells[0]);
                checked += 1;
            }
        }
        assert_eq!(checked, 104);
    }

    #[test]
    fn 막힘이라는_말은_막힌_상태에만_나온다() {
        for line in matrix_rows() {
            let name = line.trim_matches('|').split(" | ").next().unwrap().trim();
            let (observed, memory) = input(name);
            let view = view(&observed, &memory, NOW);
            let blocked = Screen::raw(&observed).net_blocked();
            assert_eq!(view.band.contains("막힘"), blocked, "{name}");
            assert_eq!(detail_cell(&view).contains("없음(막힘)"), blocked, "{name}");
        }
    }

    #[test]
    fn 값이_없으면_지어내지_않는다() {
        let connected = Observed::Active(Active {
            path: Some(Path::Relay),
            last_checked_unix: None,
            ..active("home", ActiveState::Connected)
        });
        let view = view(&connected, &memory(), NOW);
        let values: Vec<&str> = view
            .detail
            .sections
            .iter()
            .flat_map(|section| &section.rows)
            .map(|row| row.value.as_str())
            .collect();
        assert_eq!(
            values,
            [
                "집 · 우리 집 인터넷 회선",
                "중계",
                MISSING,
                MISSING,
                MISSING,
                MISSING,
                MISSING,
                "측정 기능 준비 중"
            ]
        );
        assert_eq!(view.rows, [row("이번 달 중계", MISSING)]);
    }

    #[test]
    fn 판정_전에는_버튼도_다시_시작_안내도_없다() {
        let view = view(&Observed::Unreachable(Reach::Checking), &memory(), NOW);
        assert_eq!(view.title, "상태를 확인하는 중");
        assert_eq!(view.band, "보호 여부 확인 중");
        assert!(view.actions.is_empty());
        assert_eq!(view.todo, None);
    }

    #[test]
    fn 명령_실패_상자는_상태를_바꾸지_않고_다른_안내를_접는다() {
        let blocked = Observed::Active(active("home", ActiveState::Blocked));
        let plain_view = view(&blocked, &memory(), NOW);
        let failed = Memory {
            failure: Some(Failure {
                kind: FailureKind::Release,
                lost: None,
                detail: "차단표 삭제 실패".into(),
            }),
            ..memory()
        };
        let view = view(&blocked, &failed, NOW);
        assert_eq!(view.title, plain_view.title);
        assert_eq!(view.band, plain_view.band);
        assert_eq!(view.actions, plain_view.actions);
        assert_eq!(view.todo, None);
        let failure = view.failure.unwrap();
        assert_eq!(failure.text, "잠시 뒤 다시 해 보세요.");
        assert_eq!(
            failure.steps,
            [
                "잠시 뒤 \"보호 없이 인터넷 쓰기…\"를 누르세요.",
                "PC를 다시 시작한 뒤 같은 버튼을 누르세요.",
                "그래도 안 되면 사용 설명서의 손 복구 절차를 따르세요."
            ]
        );
        assert_eq!(
            failure.detail.unwrap(),
            "서비스가 알린 내용: 차단표 삭제 실패"
        );
        // 둘째 문장은 다시 조회한 상태로 고르고, 취소였으면 제목이 다르다.
        let connecting = Observed::Active(active("home", ActiveState::Connecting));
        let failed = Memory {
            failure: Some(Failure {
                kind: FailureKind::Cancel,
                lost: None,
                detail: String::new(),
            }),
            ..memory()
        };
        let failure = super::view(&connecting, &failed, NOW).failure.unwrap();
        assert_eq!(failure.title.as_deref(), Some("취소하지 못했습니다"));
        assert_eq!(
            failure.text,
            "연결을 계속 시도하고 있습니다. 다시 해 보세요."
        );
    }

    #[test]
    fn 끝나지_않음은_누른_때부터_연결_제한_시간에_여유를_더해_판정한다() {
        for exit in ["seoul", "home"] {
            let limit = 15 + LATE_MARGIN_SECONDS;
            let (observed, mut memory) = pending(exit, true, false, NOW - limit);
            memory.connect_timeout_seconds = Some(15);
            assert_eq!(view(&observed, &memory, NOW).title, "연결을 취소하는 중");
            let late = view(&observed, &memory, NOW + 1);
            assert_eq!(late.title, "취소가 끝나지 않았습니다");
            assert!(late.actions.is_empty());
            // 파이프를 여는 대기 6초, 서비스의 가장 긴 해제(제한 시간 + 73초), 답 뒤의 조회 11초, 조회 간격 1초가
            // 모두 겹친 때(제한 시간 + 91초)에도 아직이다.
            let (observed, mut memory) = pending(exit, true, false, NOW - (15 + 6 + 73 + 11 + 1));
            memory.connect_timeout_seconds = Some(15);
            assert_eq!(view(&observed, &memory, NOW).title, "연결을 취소하는 중");
        }
    }

    #[test]
    fn 연결_버튼이_없는_화면에서_명세_15_19절의_다섯_상자는_다시_연결하라고_하지_않는다() {
        // 표의 다섯 줄. "해제 후 다시 연결"의 해제 단계는 한 줄에 종류가 둘이다.
        let kinds = [
            (FailureKind::Connect, None),
            (FailureKind::Connect, Some(Lost::Unanswered)),
            (FailureKind::NotHeld(Stopped::Connect), None),
            (FailureKind::NotConfirmed(Stopped::Connect), None),
            (FailureKind::NotHeld(Stopped::ReleaseThenConnect), None),
            (FailureKind::NotConfirmed(Stopped::ReleaseThenConnect), None),
        ];
        let unblock = "아래에서 차단을 풀 수 있습니다.";
        let (mut without, mut pointed, mut with, mut released) = (0, 0, 0, 0);
        for row in matrix_rows().map(|line| line.split('|').nth(1).unwrap().trim()) {
            for (kind, lost) in kinds {
                let (observed, mut memory) = input(row);
                memory.failure = Some(Failure {
                    kind,
                    detail: String::new(),
                    lost,
                });
                let mut view = view(&observed, &memory, NOW);
                let Some(failure) = view.failure.clone() else {
                    continue;
                };
                let acts: Vec<_> = buttons(&mut view).map(|action| action.act).collect();
                let note = format!("{row} {kind:?} {lost:?}: {}", failure.text);
                if acts.contains(&"connect") || acts.contains(&"reconnect") {
                    assert!(!failure.text.contains(unblock), "{note}");
                    with += 1;
                    continue;
                }
                without += 1;
                // 멈춘 것이 해제이면 여느 해제 상자의 번호를 쓰고, 방금 거부된 해제를 풀 길로 가리키지 않는다.
                if let FailureKind::NotHeld(Stopped::ReleaseThenConnect)
                | FailureKind::NotConfirmed(Stopped::ReleaseThenConnect) = kind
                {
                    memory.failure = Some(Failure {
                        kind: match kind {
                            FailureKind::NotHeld(_) => FailureKind::NotHeld(Stopped::Release),
                            _ => FailureKind::NotConfirmed(Stopped::Release),
                        },
                        detail: String::new(),
                        lost,
                    });
                    let release = super::view(&observed, &memory, NOW).failure.unwrap();
                    assert_eq!(failure.steps, release.steps, "{note}");
                    assert!(!failure.steps.is_empty(), "{note}");
                    assert!(!failure.text.contains(unblock), "{note}");
                    released += 1;
                    continue;
                }
                assert!(failure.steps.is_empty(), "{note}");
                assert!(
                    !failure.text.contains("다시 연결하세요")
                        && !failure.text.contains("다시 연결해 보세요")
                        && failure.text != "다시 해 보세요.",
                    "{note}"
                );
                // 푸는 길은 차단이 있는 것을 아는 화면에서만 가리킨다. 그 화면들에는 해제 버튼이 있다.
                let known_block = matches!(
                    Screen::of(&observed, &memory),
                    Screen::OffBlocked(..) | Screen::Unconfigured(_, true)
                );
                assert_eq!(failure.text.ends_with(unblock), known_block, "{note}");
                assert!(!known_block || acts.contains(&"askRelease"), "{note}");
                pointed += usize::from(known_block);
            }
        }
        assert!(
            without > pointed && pointed > 0 && with > 0 && released > 0,
            "{without} {pointed} {with} {released}"
        );

        // 잠시 뒤 풀릴 수 있는 까닭의 상자는 글이 하나다. 어느 화면에서도 연결 버튼을 가리키지 않는다.
        for row in matrix_rows().map(|line| line.split('|').nth(1).unwrap().trim()) {
            let (observed, mut memory) = input(row);
            memory.failure = Some(Failure {
                kind: FailureKind::Busy,
                detail: String::new(),
                lost: None,
            });
            if let Some(failure) = view(&observed, &memory, NOW).failure {
                assert!(!failure.text.contains("연결"), "{row}: {}", failure.text);
                assert!(failure.steps.is_empty(), "{row}");
            }
        }

        // "해제 후 다시 연결"이 있는 보호되지 않음은 연결 버튼이 있는 화면이다.
        let (observed, mut unprotected) = input("보호되지 않음");
        unprotected.failure = Some(Failure {
            kind: FailureKind::NotHeld(Stopped::Connect),
            detail: String::new(),
            lost: None,
        });
        let mut drawn = view(&observed, &unprotected, NOW);
        assert!(buttons(&mut drawn).any(|action| action.act == "reconnect"));
        assert_eq!(
            drawn.failure.unwrap().steps,
            [NOT_HELD_CONNECT, NOT_HELD_RESTART_CONNECT]
        );
        unprotected.failure = Some(Failure {
            kind: FailureKind::NotConfirmed(Stopped::Connect),
            detail: String::new(),
            lost: None,
        });
        assert_eq!(
            view(&observed, &unprotected, NOW).failure.unwrap().steps,
            [NOT_CONFIRMED_CONNECT, NOT_CONFIRMED_RESTART_CONNECT]
        );

        // 연결 버튼이 없는 막힌 꺼짐의 글 다섯.
        let blocked_off = Observed::OffBlocked(Config::Unreadable, Vpn::Off);
        let text = |kind, lost| {
            let mut memory = memory();
            memory.failure = Some(Failure {
                kind,
                detail: String::new(),
                lost,
            });
            view(&blocked_off, &memory, NOW).failure.unwrap().text
        };
        assert_eq!(
            text(FailureKind::NotHeld(Stopped::Connect), None),
            "앞의 연결을 안전하게 정리할 수 없어 새로 연결하지 못했습니다. 아래에서 차단을 풀 수 있습니다."
        );
        assert_eq!(
            text(FailureKind::NotConfirmed(Stopped::Connect), None),
            "차단이 걸려 있는지 확인하지 못해 새로 연결하지 못했습니다. 아래에서 차단을 풀 수 있습니다."
        );
        assert_eq!(
            text(FailureKind::NotHeld(Stopped::ReleaseThenConnect), None),
            "지금은 VPN을 안전하게 끌 수 없어 해제를 멈췄고, 다시 연결도 보내지 않았습니다."
        );
        assert_eq!(
            text(FailureKind::NotConfirmed(Stopped::ReleaseThenConnect), None),
            "차단이 걸려 있는지 확인하지 못해 해제를 멈췄고, 다시 연결도 보내지 않았습니다."
        );
        assert_eq!(
            text(FailureKind::Connect, None),
            "지금은 이 화면에서 다시 연결할 수 없습니다. 아래에서 차단을 풀 수 있습니다."
        );
        assert_eq!(
            text(FailureKind::Connect, Some(Lost::Unanswered)),
            "연결이 시작됐는지 알 수 없습니다. 아래에서 차단을 풀 수 있습니다."
        );
    }

    #[test]
    fn 상자가_가리키는_버튼은_그_화면에_있다() {
        // 3회 시험 3-10: 상자가 "해제하세요"라고 했는데 그 화면에는 그 이름의 버튼이 없었다.
        let lost = [None, Some(Lost::Unanswered), Some(Lost::Unsent)];
        let stopped = [
            Stopped::Release,
            Stopped::Cancel,
            Stopped::ReleaseThenConnect,
            Stopped::Connect,
        ];
        // 꺼짐에서만 뜨는 "정리를 마치지 못했습니다"는 뺀다. 그 상자의 "한 번 더 해제하세요"는 그대로다(디자인 3.15).
        let mut kinds = vec![
            FailureKind::Connect,
            FailureKind::ConnectConfig,
            FailureKind::ConnectNoExit,
            FailureKind::Reconnect,
            FailureKind::ReconnectRefused,
            FailureKind::Release,
            FailureKind::Cancel,
            FailureKind::Start,
            FailureKind::StartDisabled,
            FailureKind::Busy,
        ];
        kinds.extend(stopped.map(FailureKind::NotHeld));
        kinds.extend(stopped.map(FailureKind::NotConfirmed));
        // 지금 그 버튼을 누르라는 항목. 다시 시작한 뒤에 누르라는 항목과 끝이 같아 글로 가르지 못한다.
        // 지금 누르라는 새 문장을 더하면 여기에도 더한다.
        let presses = |steps: &[String]| {
            steps.iter().any(|step| {
                [RETRY_BELOW, RETRY_BELOW_SOON, NOT_HELD_BELOW].contains(&step.as_str())
                    || step.ends_with(&format!("\"{RELEASE}\"로 연결과 차단을 푸세요."))
            })
        };
        // 이름으로 가리키는 다른 버튼도 그 화면에 있다.
        let named = |said: &str, labels: &[String]| {
            for name in ["서비스 시작", "다시 확인"] {
                assert!(
                    !said.contains(&format!("\"{name}\""))
                        || labels.iter().any(|label| label == name),
                    "{said}"
                );
            }
        };
        let mut pointed = 0;
        let mut plain = 0;
        let rows = matrix_rows().map(|line| line.split('|').nth(1).unwrap().trim());
        for (row, &kind, lost) in rows.flat_map(|row| {
            let kinds = kinds.iter();
            kinds.flat_map(move |kind| lost.map(move |lost| (row, kind, lost)))
        }) {
            let (observed, mut memory) = input(row);
            memory.failure = Some(Failure {
                kind,
                detail: String::new(),
                lost,
            });
            let mut view = view(&observed, &memory, NOW);
            // 화면은 따옴표 안을 버튼 이름으로 보고 따옴표 없이 굵게 그린다. 버튼이 아닌 따옴표는 하나뿐이다.
            let mut names = Vec::new();
            quoted_names(&serde_json::to_value(&view).unwrap(), &mut names);
            for name in names {
                assert!(
                    BUTTON_NAMES.contains(&name.as_str())
                        || format!("\"{name}\"") == view.labels.plain_quote,
                    "{row} {kind:?}: {name}"
                );
            }
            let labels: Vec<String> = buttons(&mut view)
                .map(|action| action.label.to_string())
                .collect();
            let shown = labels.iter().any(|label| label == RELEASE);
            let connectable =
                buttons(&mut view).any(|action| matches!(action.act, "connect" | "reconnect"));
            // 서비스 시작이 실패한 상자만 그 버튼이 없는 화면에서 그려지지 않는다.
            let Some(failure) = view.failure.take() else {
                assert!(
                    matches!(kind, FailureKind::Start | FailureKind::StartDisabled),
                    "{row} {kind:?}"
                );
                assert!(!labels.iter().any(|label| label == "서비스 시작"), "{row}");
                continue;
            };
            assert!(
                !matches!(kind, FailureKind::Start | FailureKind::StartDisabled)
                    || labels.iter().any(|label| label == "서비스 시작"),
                "{row} {kind:?}"
            );
            let said = format!("{} {}", failure.text, failure.steps.join(" "));
            let note = format!("{row} {kind:?} {lost:?}: {said}");
            named(&said, &labels);
            // 끄려던 상자의 목록은 버튼이 있으면 반드시 그 이름으로 가리키고, 없으면 가리키지 않는다.
            let releasing = !failure.steps.is_empty()
                && match kind {
                    FailureKind::Release | FailureKind::Cancel => lost != Some(Lost::Unsent),
                    // 연결 버튼이 없는 화면에서는 "해제 후 다시 연결"의 멈춘 해제도 여느 해제처럼 안내한다.
                    FailureKind::NotHeld(stopped) | FailureKind::NotConfirmed(stopped) => {
                        matches!(stopped, Stopped::Release | Stopped::Cancel)
                            || (stopped == Stopped::ReleaseThenConnect && !connectable)
                    }
                    _ => false,
                };
            let points = presses(&failure.steps);
            assert_eq!(points, shown && releasing, "{note}");
            assert!(!said.contains("같은 버튼") || points, "{note}");
            assert!(!said.contains("아래의"), "{note}");
            assert!(!failure.text.contains(RELEASE), "{note}");
            assert!(!said.contains("해제하세요") || !shown, "{note}");
            assert!(!said.contains("해제를 누르"), "{note}");
            // 번호가 하나뿐인 목록은 없다.
            assert_ne!(failure.steps.len(), 1, "{note}");
            // 다시 시작하면 인터넷이 열릴 수 있다는 경고는 차단을 확인하지 못한 상자에만, 다시 시작하라는 번호 안에 있다.
            // 다른 상자의 다시 시작은 차단이 남는 경우라 그렇게 말하면 틀린다.
            let unconfirmed = matches!(kind, FailureKind::NotConfirmed(_));
            assert!(!failure.text.contains("VPN 없이 열릴"), "{note}");
            for step in failure
                .steps
                .iter()
                .filter(|step| step.contains("PC를 다시 시작"))
            {
                assert_eq!(step.contains("VPN 없이 열릴 수 있"), unconfirmed, "{note}");
            }
            // 연결 버튼이 없는 화면에서 멈춘 연결의 상자에는 번호가 없어 그 경고도 없다(명세 15.19절의 3).
            assert_eq!(
                said.contains("VPN 없이 열릴 수 있"),
                unconfirmed && !failure.steps.is_empty(),
                "{note}"
            );
            // 손 복구는 다시 시작한 뒤에만 권하고, 안전하게 끌 수 없어 멈춘 상자에서는 권하지 않는다.
            if let Some(by_hand) = failure
                .steps
                .iter()
                .position(|step| step.contains("손 복구"))
            {
                assert!(
                    by_hand > 0 && failure.steps[by_hand - 1].contains("PC를 다시 시작"),
                    "{note}"
                );
                assert!(
                    !matches!(kind, FailureKind::NotHeld(_) | FailureKind::NotConfirmed(_)),
                    "{note}"
                );
            }
            // 상자에서 뺀 상태는 그 화면의 띠가 말한다.
            match Screen::of(&observed, &memory) {
                Screen::Recovering(_)
                | Screen::Rechecking(_)
                | Screen::Blocked(_)
                | Screen::OffBlocked(..) => {
                    assert!(
                        view.band.starts_with("인터넷 막힘"),
                        "{note}: {}",
                        view.band
                    )
                }
                Screen::Unprotected(_) => assert_eq!(view.band, LEAKING_BAND, "{note}"),
                Screen::Unstated(_) => assert_eq!(view.band, "보호 여부 알 수 없음", "{note}"),
                _ => {}
            }
            pointed += usize::from(points);
            plain += usize::from(releasing && !points);
        }
        assert!(pointed > 0 && plain > 0, "{pointed} {plain}");

        // 화면의 안내 상자도 같다.
        let mut pointed = 0;
        for row in matrix_rows().map(|line| line.split('|').nth(1).unwrap().trim()) {
            let (observed, memory) = input(row);
            let mut view = view(&observed, &memory, NOW);
            let labels: Vec<String> = buttons(&mut view)
                .map(|action| action.label.to_string())
                .collect();
            let shown = labels.iter().any(|label| label == RELEASE);
            for notice in view.todo.iter().chain(&view.firewall) {
                let said = format!("{row}: {} {}", notice.text, notice.steps.join(" "));
                named(&said, &labels);
                assert!(!presses(&notice.steps) || shown, "{said}");
                assert!(
                    !said.contains("같은 버튼") && !said.contains("아래의"),
                    "{said}"
                );
                assert!(!said.contains("VPN 없이 열릴"), "{said}");
                assert_ne!(notice.steps.len(), 1, "{said}");
                pointed += usize::from(presses(&notice.steps));
            }
        }
        assert!(pointed > 0);

        // "아래에서 …"는 종류가 무엇이든 그 화면에 있는 버튼만 가리킨다. 받아들여진 연결의 두 상자가
        // "아래에서"라고 말하는 것은 막힌 화면에서뿐이라 거기서만 본다. 나머지 종류는 모든 화면에서 본다.
        kinds.extend([FailureKind::ConnectStopped, FailureKind::ConnectNotYet]);
        let mut both = 0;
        let mut release_only = 0;
        for row in matrix_rows().map(|line| line.split('|').nth(1).unwrap().trim()) {
            for &kind in &kinds {
                let (observed, mut memory) = input(row);
                let blocked = matches!(
                    Screen::raw(&observed),
                    Screen::Blocked(_) | Screen::OffBlocked(..)
                );
                if !blocked
                    && matches!(
                        kind,
                        FailureKind::ConnectStopped | FailureKind::ConnectNotYet
                    )
                {
                    continue;
                }
                memory.failure = Some(Failure {
                    kind,
                    detail: String::new(),
                    lost: None,
                });
                let mut view = view(&observed, &memory, NOW);
                let Some(failure) = view.failure.clone() else {
                    assert!(matches!(
                        kind,
                        FailureKind::Start | FailureKind::StartDisabled
                    ));
                    continue;
                };
                // 화면은 펼친 "자세히"를 상자의 제목으로 기억한다. 함께 서는 두 상자의 제목이 같으면 안 된다.
                assert!(
                    view.todo
                        .as_ref()
                        .is_none_or(|todo| todo.title != failure.title),
                    "{row} {kind:?}"
                );
                let text = failure.text;
                let acts: Vec<_> = buttons(&mut view).map(|action| action.act).collect();
                let connect =
                    text.contains("아래에서 다시 연결하") || text.contains("아래에서 연결하");
                if connect {
                    assert!(
                        acts.contains(&"connect") || acts.contains(&"reconnect"),
                        "{row} {kind:?}: {text}"
                    );
                    both += 1;
                }
                if text.contains("아래에서") {
                    assert!(acts.contains(&"askRelease"), "{row} {kind:?}: {text}");
                    release_only += usize::from(!connect);
                }
            }
        }
        assert!(both > 0 && release_only > 0, "{both} {release_only}");
    }

    #[test]
    fn 차단됨의_실패_상자는_자기_글이_없으면_차단의_이유를_자세히에_싣는다() {
        // 상자가 뜨면 화면의 안내가 접혀 서비스의 이유를 볼 길이 사라졌다.
        let blocked = Observed::Active(active("home", ActiveState::Blocked));
        let mut memory = memory();
        // 화면의 안내에서는 그 화면의 글이라 머리말을 가르지 않는다.
        assert_eq!(
            view(&blocked, &memory, NOW).todo.unwrap().detail.as_deref(),
            Some("서비스가 알린 내용: 서비스 문장")
        );
        for kind in [FailureKind::ConnectNotYet, FailureKind::Busy] {
            memory.failure = Some(Failure {
                kind,
                detail: String::new(),
                lost: None,
            });
            let failure = view(&blocked, &memory, NOW).failure.unwrap();
            assert_eq!(
                failure.detail.as_deref(),
                Some("지금 상태에 대해 서비스가 알린 내용: 서비스 문장")
            );
            // 서비스의 글이 없으면 "자세히"를 두지 않는다.
            let silent = Observed::Active(Active {
                error: None,
                ..active("home", ActiveState::Blocked)
            });
            assert_eq!(view(&silent, &memory, NOW).failure.unwrap().detail, None);
        }
        // 자기 글이 있는 상자는 그 글을 싣는다.
        memory.failure.as_mut().unwrap().detail = "거부의 까닭".into();
        let failure = view(&blocked, &memory, NOW).failure.unwrap();
        assert_eq!(
            failure.detail.as_deref(),
            Some("서비스가 알린 내용: 거부의 까닭")
        );
    }

    #[test]
    fn 설정이_없는_막힌_꺼짐은_실패_상자가_떠도_안내를_남긴다() {
        // "다시 확인"이 무엇을 확인하는지와 연결 버튼이 없는 까닭이 이 안내에만 있다.
        let mut kept = 0;
        for row in matrix_rows().map(|line| line.split('|').nth(1).unwrap().trim()) {
            let (observed, mut memory) = input(row);
            let plain = view(&observed, &memory, NOW);
            memory.failure = Some(Failure {
                kind: FailureKind::Busy,
                detail: String::new(),
                lost: None,
            });
            let failed = view(&observed, &memory, NOW);
            let screen = Screen::raw(&observed);
            if matches!(
                screen,
                Screen::OffBlocked(Config::Missing | Config::Unreadable, Vpn::Off)
            ) {
                let todo = failed.todo.clone().unwrap();
                assert_eq!(Some(&todo), plain.todo.as_ref(), "{row}");
                assert!(
                    todo.title.unwrap().contains("설정 파일")
                        && todo.text.contains("\"다시 확인\"을 누르세요"),
                    "{row}"
                );
                kept += 1;
            } else if !matches!(screen, Screen::Leaving) {
                assert_eq!(failed.todo, None, "{row}");
                // 출구 카드의 머리글도 안내라 함께 접힌다.
                assert!(
                    failed.cards.is_none_or(|cards| cards.caption.is_none()),
                    "{row}"
                );
            }
        }
        assert!(kept > 0);
        // 설정이 없어도 출구를 모르는 차단됨은 다른 화면이다. "다시 확인"이 없고 안내도 다른 글이라 접는다.
        for config in [Config::Missing, Config::Unreadable] {
            let mut memory = memory();
            memory.failure = Some(Failure {
                kind: FailureKind::Busy,
                detail: String::new(),
                lost: None,
            });
            let lost = Observed::OffBlocked(config, Vpn::Unknown);
            assert_eq!(view(&lost, &memory, NOW).todo, None, "{config:?}");
        }
    }

    #[test]
    fn 손_복구는_다시_시작하고_앱에서_해제해_본_뒤에_권한다() {
        // 드라이버를 안전하게 내릴 수 없는 상태에서는 손 복구가 안전하지 않고, 이 화면들은 그 상태인지 모른다.
        let after_restart = [
            "PC를 다시 시작하세요. 켜진 뒤에도 막혀 있으면 \"보호 없이 인터넷 쓰기…\"를 누르세요.",
            "그래도 안 되면 사용 설명서의 손 복구 절차를 따르세요.",
        ];
        let todo = |observed: &Observed, memory: &Memory, now| {
            let todo = view(observed, memory, now).todo.unwrap();
            (todo.text, todo.steps, todo.detail)
        };
        let connected = Observed::Active(active("home", ActiveState::Connected));
        let mut leaving = memory();
        leaving.pressed_disconnect(&connected, NOW);
        let (text, steps, detail) = todo(&connected, &leaving, NOW + late_seconds(&leaving) + 1);
        assert_eq!(text, "조금 더 기다려도 끝나지 않으면 PC를 다시 시작하세요.");
        assert_eq!(
            (steps.as_slice(), detail),
            (&after_restart.map(String::from)[..], None)
        );
        let (text, steps, detail) = todo(&Observed::Unreachable(Reach::Stopped), &memory(), NOW);
        assert_eq!(text, "\"서비스 시작\"으로 켜세요.");
        assert_eq!(steps[0], "\"서비스 시작\"을 누르세요.");
        assert_eq!(
            (&steps[1..], detail),
            (&after_restart.map(String::from)[..], None)
        );
        let (text, steps, detail) = todo(&Observed::Unreachable(Reach::Hung), &memory(), NOW);
        assert_eq!(text, "PC를 다시 시작하세요.");
        assert_eq!(
            (steps.as_slice(), detail),
            (&after_restart.map(String::from)[..], None)
        );
        // 서비스가 없으면 앱에서 해제할 길이 없다. 할 일이 하나라 번호 없이 "자세히"의 문단으로 둔다.
        assert_eq!(
            todo(&Observed::Unreachable(Reach::NotInstalled), &memory(), NOW),
            (
                "사용 설명서의 설치 절차를 따라 서비스를 설치한 뒤 \"다시 확인\"을 누르세요.".to_string(),
                Vec::new(),
                Some("인터넷이 막힌 채 풀리지 않으면 PC를 다시 시작한 뒤 사용 설명서의 손 복구 절차를 따르세요.".to_string())
            )
        );
    }

    #[test]
    fn 해제하는_중이_길어지면_곧_끝난다고_말하지_않는다() {
        let connected = Observed::Active(active("home", ActiveState::Connected));
        let mut memory = memory();
        memory.pressed_disconnect(&connected, NOW);
        let said = |view: View| {
            view.sub
                .iter()
                .map(|span| span.text.as_str())
                .collect::<String>()
        };
        let sub = |now| said(view(&connected, &memory, now));
        assert_eq!(sub(NOW + LEAVING_LONG_AFTER_SECONDS - 1), "곧 끝납니다.");
        assert_eq!(
            sub(NOW + LEAVING_LONG_AFTER_SECONDS),
            "평소보다 오래 걸리고 있습니다. 끝날 때까지 기다려 주세요."
        );
        // 서울 연결의 취소는 확인의 한도만 말한다. 취소 전체가 그 안에 끝난다고 읽히지 않게.
        let (observed, mut memory) = pending("seoul", true, false, NOW);
        memory.connect_timeout_seconds = Some(15);
        assert_eq!(
            said(view(&observed, &memory, NOW + 30)),
            "진행 중인 확인(최대 15초)이 있으면 끝난 뒤에 취소됩니다."
        );
        // 시작하지 못하고 멈춘 연결의 취소는 확인을 기다리는 것이 아니다. 확인이 있다고 잘라 말하지 않는다.
        memory.connect_timeout_seconds = None;
        assert_eq!(
            said(view(&observed, &memory, NOW + 30)),
            "진행 중인 확인이 있으면 끝난 뒤에 취소됩니다."
        );
    }

    #[test]
    fn 해제를_누르면_서비스가_알리기_전에도_보호_중이라고_말하지_않는다() {
        let connected = Observed::Active(active("home", ActiveState::Connected));
        let mut memory = memory();
        memory.pressed_disconnect(&connected, NOW);
        let view = view(&connected, &memory, NOW);
        assert_eq!(view.title, "해제하는 중");
        assert_eq!(view.band, "차단을 푸는 중 · 풀리면 VPN 없이 나가게 됩니다");
        assert!(view.actions.is_empty());
        assert_eq!(view.busy, None);
        assert_ne!(view.key, key(&connected));
    }

    #[test]
    fn 연결을_누르면_화면을_앞질러_바꾸지_않고_버튼만_진행으로_둔다() {
        let mut memory = memory();
        memory.pressed("connect", Some("home".into()), Some(&Observed::Off), NOW);
        let pressed = view(&Observed::Off, &memory, NOW);
        assert_eq!(pressed.title, "VPN이 꺼져 있습니다");
        assert_eq!(
            pressed.busy,
            Some(BusyView {
                act: "connect".into(),
                argument: Some("home".into()),
                waiting: false
            })
        );
        assert!(view(&Observed::Off, &memory, NOW + 1).busy.unwrap().waiting);
        let disabled: Vec<bool> = pressed
            .cards
            .unwrap()
            .items
            .iter()
            .map(|card| card.action.disabled)
            .collect();
        assert_eq!(disabled, [false, true]);
    }

    #[test]
    fn 실패_상자의_문장은_경우마다_다르다() {
        let text = |kind, lost, observed: &Observed| {
            let mut memory = memory();
            memory.failure = Some(Failure {
                kind,
                detail: String::new(),
                lost,
            });
            let notice = view(observed, &memory, NOW).failure.unwrap();
            (notice.title.unwrap(), notice.text)
        };
        let steps = |kind, lost, observed: &Observed| {
            let mut memory = memory();
            memory.failure = Some(Failure {
                kind,
                detail: String::new(),
                lost,
            });
            view(observed, &memory, NOW).failure.unwrap().steps
        };
        let blocked = Observed::Active(active("home", ActiveState::Blocked));
        let (unsent, unanswered) = (Some(Lost::Unsent), Some(Lost::Unanswered));
        let lost_exit = input("차단됨인데 출구를 모름(BLOCKED, 출구 없음: 상태 파일을 읽지 못함)");
        let lost_exit = view(&lost_exit.0, &lost_exit.1, NOW);
        assert_eq!(lost_exit.todo.unwrap().text, "다시 보호하려면 먼저 차단을 푼 뒤 출구를 골라 연결하세요. 차단을 푼 때부터 새 연결이 확인될 때까지는 VPN 없이 나갑니다.");
        assert_eq!(
            lost_exit.labels.steps_lead,
            "차례로 해 보고, 되면 멈추세요."
        );
        assert_eq!(
            text(FailureKind::ConnectConfig, None, &Observed::Off).1,
            "설정 파일을 확인한 뒤 다시 해 보세요."
        );
        // 실패한 연결이 막힘을 남길 수 있어 "상태는 그대로"라고 말하지 않는다.
        for observed in [&Observed::Off, &blocked] {
            assert_eq!(
                text(FailureKind::Connect, None, observed).1,
                "다시 해 보세요."
            );
        }
        // 보내지 못한 것과 답을 받지 못한 것은 다른 말이다(명세 15.12절).
        let (title, body) = text(FailureKind::Connect, unsent, &Observed::Off);
        assert_eq!(title, "연결을 시작하지 못했습니다");
        assert_eq!(body, "서비스에 닿지 못해 연결 명령을 보내지 못했습니다.");
        let (title, body) = text(FailureKind::Connect, unanswered, &Observed::Off);
        assert_eq!(title, "연결 명령의 답을 받지 못했습니다");
        assert_eq!(
            body,
            "연결이 시작됐는지 알 수 없습니다. 조금 뒤에도 화면이 그대로면 다시 연결하세요."
        );
        assert!(text(FailureKind::ConnectNoExit, None, &blocked)
            .1
            .contains("어느 출구"));
        let (title, body) = text(FailureKind::Cancel, unsent, &blocked);
        assert_eq!(title, "취소하지 못했습니다");
        assert_eq!(body, "서비스에 닿지 못해 취소 명령을 보내지 못했습니다.");
        assert_eq!(steps(FailureKind::Cancel, unsent, &blocked), ["인터넷이 막힌 채 풀리지 않으면 PC를 다시 시작한 뒤 \"보호 없이 인터넷 쓰기…\"를 누르세요.", "그래도 안 되면 사용 설명서의 손 복구 절차를 따르세요."]);
        let (title, body) = text(FailureKind::Release, unanswered, &blocked);
        assert_eq!(title, "해제 명령의 답을 받지 못했습니다");
        assert_eq!(
            body,
            "해제되지 않았을 수 있습니다. 조금 뒤에도 그대로면 다시 해 보세요."
        );
        assert_eq!(
            steps(FailureKind::Release, unanswered, &blocked),
            [
                "조금 뒤 \"보호 없이 인터넷 쓰기…\"를 누르세요.",
                "PC를 다시 시작한 뒤 같은 버튼을 누르세요.",
                "그래도 안 되면 사용 설명서의 손 복구 절차를 따르세요."
            ]
        );
        // 그 버튼이 없는 화면에서는 누른 것을 다시 하라고 하고, 다시 시작에 조건을 단다.
        let connected = Observed::Active(active("home", ActiveState::Connected));
        assert_eq!(
            text(FailureKind::Cancel, unanswered, &connected).1,
            "취소되지 않았을 수 있습니다. 조금 뒤에도 화면이 그대로면 다시 취소하세요."
        );
        assert_eq!(
            steps(FailureKind::Cancel, unanswered, &connected),
            ["조금 뒤 다시 취소하세요.", "인터넷이 막힌 채 풀리지 않으면 PC를 다시 시작한 뒤 \"보호 없이 인터넷 쓰기…\"를 누르세요.", "그래도 안 되면 사용 설명서의 손 복구 절차를 따르세요."]
        );
        assert_eq!(
            steps(FailureKind::Release, unanswered, &connected)[0],
            "조금 뒤 다시 해제하세요."
        );
        assert_eq!(
            text(FailureKind::Cancel, unanswered, &blocked).0,
            "취소 명령의 답을 받지 못했습니다"
        );
        assert_eq!(
            text(FailureKind::Release, None, &blocked).0,
            "해제하지 못했습니다"
        );
        assert_eq!(
            text(FailureKind::Release, None, &unconfigured(true)).1,
            "차단은 걸려 있습니다. 잠시 뒤 다시 해 보세요."
        );
        assert_eq!(
            steps(FailureKind::Release, None, &unconfigured(true)),
            ["잠시 뒤 \"보호 없이 인터넷 쓰기…\"를 누르세요.", "인터넷이 막힌 채 풀리지 않으면 PC를 다시 시작한 뒤 \"보호 없이 인터넷 쓰기…\"를 누르세요.", "그래도 안 되면 사용 설명서의 손 복구 절차를 따르세요."]
        );
        assert_eq!(
            text(FailureKind::Release, None, &unconfigured(false)).1,
            "다시 해 보고, 되풀이되면 PC를 다시 시작하세요."
        );
        assert!(steps(FailureKind::Release, None, &unconfigured(false)).is_empty());
        // "그대로"라고 하지 않는다. 연결 중에 누른 취소가 실패한 사이 연결됨이 됐을 수 있다.
        assert_eq!(
            text(
                FailureKind::Cancel,
                None,
                &Observed::Active(active("home", ActiveState::Connected))
            )
            .1,
            "지금은 연결돼 있습니다. 다시 해 보고, 되풀이되면 PC를 다시 시작하세요."
        );
        // 띠와 제목이 말하는 상태(막힘, 보호 없이 나감, 알 수 없음)는 상자에서 되풀이하지 않는다.
        // 서비스의 모르는 종류는 종류 없는 실패(Release)로 읽힌다.
        let held = FailureKind::NotHeld(Stopped::Release);
        let unconfirmed = FailureKind::NotConfirmed(Stopped::Release);
        let mut exposed = active("home", ActiveState::Blocked);
        exposed.killswitch_active = false;
        let exposed = Observed::Active(exposed);
        let unstated = Observed::Unstated("차단을 확인하지 못함".into());
        for kind in [held, unconfirmed, FailureKind::Release, FailureKind::Cancel] {
            for observed in [&blocked, &exposed, &unstated] {
                let body = text(kind, None, observed).1;
                assert!(!body.contains("막혀 있습니다"), "{kind:?}: {body}");
                assert!(!body.contains("차단은 걸려"), "{kind:?}: {body}");
                assert!(!body.contains("보호"), "{kind:?}: {body}");
                assert!(!body.contains("이 화면에 보이는"), "{kind:?}: {body}");
            }
        }
        assert_eq!(
            text(FailureKind::Release, None, &exposed).1,
            "다시 해 보고, 되풀이되면 PC를 다시 시작하세요."
        );
        assert_eq!(
            text(FailureKind::Release, None, &unstated).1,
            "지금 상태는 알 수 없습니다. 잠시 뒤 다시 해 보세요."
        );
        // 그 화면에 버튼이 있으면 첫 번호가 이름으로 가리킨다. 경고는 다시 시작하라는 번호 안에 있다.
        let stopped_release =
            "차단이 걸려 있는지 확인하지 못해 해제를 멈췄습니다. 잠시 뒤 다시 해 보세요.";
        for (observed, first) in [
            (&exposed, "잠시 뒤 다시 해 보세요."),
            (&unstated, "잠시 뒤 \"보호 없이 인터넷 쓰기…\"를 누르세요."),
            (&blocked, "잠시 뒤 \"보호 없이 인터넷 쓰기…\"를 누르세요."),
        ] {
            assert_eq!(text(unconfirmed, None, observed).1, stopped_release);
            assert_eq!(
                steps(unconfirmed, None, observed),
                [
                    first,
                    "PC를 다시 시작하세요. 켜지면 인터넷이 VPN 없이 열릴 수 있습니다."
                ]
            );
        }
        // 막혔는지 모르는 화면에서는 답 없는 해제의 다시 시작에도 조건을 단다. 다시 켠 뒤 그 버튼이 없을 수 있다.
        for observed in [&unstated, &unconfigured(true)] {
            assert_eq!(
                steps(FailureKind::Release, unanswered, observed),
                [
                    "조금 뒤 \"보호 없이 인터넷 쓰기…\"를 누르세요.",
                    "인터넷이 막힌 채 풀리지 않으면 PC를 다시 시작한 뒤 \"보호 없이 인터넷 쓰기…\"를 누르세요.",
                    "그래도 안 되면 사용 설명서의 손 복구 절차를 따르세요."
                ]
            );
        }
        assert_eq!(
            text(FailureKind::NotConfirmed(Stopped::Cancel), None, &connected),
            (
                "취소하지 못했습니다".to_string(),
                "차단이 걸려 있는지 확인하지 못해 취소를 멈췄습니다. 잠시 뒤 다시 해 보세요."
                    .to_string()
            )
        );
        // 연결의 실패는 어느 종류든 막혔다고 말하지 않거나, 막힌 화면에서만 말한다.
        for observed in [&exposed, &unstated] {
            for kind in [
                FailureKind::Connect,
                FailureKind::ConnectConfig,
                FailureKind::NotConfirmed(Stopped::Connect),
                FailureKind::NotHeld(Stopped::Connect),
            ] {
                let body = text(kind, None, observed).1;
                assert!(!body.contains("막혀 있습니다"), "{kind:?}: {body}");
            }
        }
        let stopped = Observed::Unreachable(Reach::Stopped);
        let (title, _) = text(FailureKind::Start, None, &stopped);
        assert_eq!(title, "서비스를 시작하지 못했습니다");
        let blocked_off = Observed::OffBlocked(Config::Listed, Vpn::Off);
        assert!(text(FailureKind::ConnectStopped, None, &Observed::Off)
            .1
            .contains("지금은 VPN 없이 나갑니다. 다시 연결해 보세요."));
        assert_eq!(
            text(FailureKind::ConnectStopped, None, &blocked_off).1,
            "연결을 시작했지만 곧 멈췄습니다. 인터넷은 막혀 있습니다. 아래에서 다시 연결하거나 차단을 푸세요."
        );
        let (title, body) = text(FailureKind::StartDisabled, None, &stopped);
        assert_eq!(title, "서비스를 시작하지 못했습니다");
        assert!(body.starts_with("HomeVPN 서비스가 \"사용 안 함\"으로 설정돼 있습니다. PC를 다시 시작해도 켜지지 않습니다."));
        assert_eq!(lost_exit.labels.plain_quote, "\"사용 안 함\"");
        let (title, body) = text(FailureKind::Start, unanswered, &stopped);
        assert_eq!(title, "서비스가 아직 시작되지 않았습니다");
        assert_eq!(body, "시작을 요청했지만 서비스가 아직 실행 중이 아닙니다.");
        assert_eq!(
            steps(FailureKind::Start, unanswered, &stopped),
            [
                "조금 뒤 \"서비스 시작\"을 다시 누르세요.",
                "PC를 다시 시작하세요."
            ]
        );
        // 그 버튼이 없는 화면에서는 이 상자를 그리지 않고 그 화면의 안내와 큰 아이콘을 그대로 둔다. 기억은 남는다.
        let mut started = memory();
        started.failure = Some(Failure {
            kind: FailureKind::Start,
            detail: String::new(),
            lost: unanswered,
        });
        for reach in [Reach::Checking, Reach::Hung, Reach::NotInstalled] {
            let observed = Observed::Unreachable(reach);
            assert_eq!(
                view(&observed, &started, NOW),
                view(&observed, &memory(), NOW)
            );
        }
        assert!(view(&stopped, &started, NOW).failure.is_some());
        let (title, body) = text(FailureKind::Reconnect, None, &Observed::Off);
        assert_eq!(title, "다시 연결하지 못했습니다");
        assert!(body.contains("지금은 VPN 없이 나갑니다"));
        let unknown = Observed::Unreachable(Reach::Stopped);
        assert!(text(FailureKind::Reconnect, None, &unknown)
            .1
            .contains("알 수 없습니다"));
        // 거부된 다시 연결은 꺼짐에서 같은 줄, 그 밖의 화면에서는 "보내지 않았습니다"를 쓰지 않는다.
        assert_eq!(
            text(FailureKind::ReconnectRefused, None, &Observed::Off),
            (title, body)
        );
        assert_eq!(
            text(FailureKind::ReconnectRefused, None, &unknown).1,
            "연결을 시작하지 못했습니다."
        );
    }

    #[test]
    fn 설정_파일을_읽지_못하는_동안의_화면() {
        let blocked = view(&unconfigured(true), &memory(), NOW);
        assert_eq!(blocked.title, "연결 상태를 확인할 수 없습니다");
        assert_eq!(blocked.icon, "ask");
        // 막혔다고도 쓸 수 있다고도 하지 않는다.
        assert_eq!(
            blocked.band,
            "인터넷이 되는지 알 수 없음 · 차단은 걸려 있음"
        );
        assert!(blocked.exit_row.is_none() && blocked.cards.is_none());
        let sheet = blocked.sheets.release.unwrap();
        assert!(
            text(&sheet.text).ends_with("다시 보호하려면 설정 파일을 되돌린 뒤 연결해야 합니다.")
        );
        assert_eq!(sheet.actions[1].label, "그대로 두기");

        let broken = Observed::Unconfigured {
            unreadable: Some("해석 실패".into()),
            killswitch_active: false,
        };
        let open = view(&broken, &memory(), NOW);
        assert_eq!(open.icon, "warn");
        assert_eq!(open.band, LEAKING_BAND);
        assert_eq!(open.band_short, "보호 없이 나갈 수 있음");
        let note = open.todo.unwrap();
        assert_eq!(note.title.as_deref(), Some("설정 파일을 읽지 못했습니다"));
        assert!(note.text.starts_with("설정 파일을 읽지 못해 어느 출구에"));
        assert_eq!(
            note.detail.as_deref(),
            Some("서비스가 알린 내용: 해석 실패")
        );
        // 풀 차단이 없어 확인 창 없이 해제한다.
        assert_eq!(open.actions[1].act, "disconnect");
        assert!(open.sheets.release.is_none());

        // 있던 "꺼짐인데 막혀 있음(설정 없음)"의 확인 창도 같은 문장을 쓰고, 버튼은 그대로다.
        let off = Observed::OffBlocked(Config::Missing, Vpn::Off);
        let sheet = view(&off, &memory(), NOW).sheets.release.unwrap();
        assert!(text(&sheet.text).ends_with("설정 파일을 되돌린 뒤 연결해야 합니다."));
        assert_eq!(sheet.actions[1].label, "계속 막아 두기");

        // 깨진 설정이면 그 화면의 안내 상자에도 서비스의 문장이 있다. 없는 설정에는 없다(명세 15.10절의 1).
        let told = Memory {
            config_error: Some("해석 실패".into()),
            ..memory()
        };
        let broken = Observed::OffBlocked(Config::Unreadable, Vpn::Off);
        let note = view(&broken, &told, NOW).todo.unwrap();
        assert_eq!(
            note.detail.as_deref(),
            Some("서비스가 알린 내용: 해석 실패")
        );
        assert_eq!(view(&off, &told, NOW).todo.unwrap().detail, None);
    }

    #[test]
    fn 연결_시작이_오래_이어지면_취소_버튼이_나온다() {
        let starting = |seconds| Memory {
            starting: true,
            starting_since: Some(NOW - seconds),
            ..memory()
        };
        let checking = Observed::Unreachable(Reach::Checking);
        assert!(view(&Observed::Off, &starting(9), NOW).actions.is_empty());
        assert!(view(&checking, &starting(9), NOW).actions.is_empty());

        let off = view(&Observed::Off, &starting(10), NOW);
        assert_eq!(off.actions[0].label, "연결 취소");
        assert_eq!(off.actions[0].act, "disconnect");
        assert!(!off.actions[0].disabled);
        assert_eq!(
            off.hint.as_deref(),
            Some("서비스가 연결 시작을 마친 뒤에 취소됩니다. 길면 1분 반쯤 걸립니다.")
        );
        let unseen = view(&checking, &starting(10), NOW);
        assert_eq!(unseen.actions[0].label, "연결 취소…");
        assert_eq!(unseen.actions[0].act, "askCancel");
        assert!(unseen.sheets.cancel.is_some());
        assert_eq!(unseen.band_short, "연결을 시작하는 중");

        // 누르면 서비스가 시작을 마칠 때까지 "취소하는 중"이다. 그 사이 연결 중이 보여도 거두지 않는다.
        for seen in [Observed::Off, checking] {
            let mut memory = starting(10);
            memory.pressed_disconnect(&seen, NOW);
            let made = view(&seen, &memory, NOW);
            assert_eq!(made.title, "연결을 취소하는 중");
            assert_eq!(
                text(&made.sub),
                "서비스가 연결 시작을 마치는 대로 취소합니다."
            );
            let connecting = Observed::Active(active("home", ActiveState::Connecting));
            memory.starting = false;
            memory.observe(Some(&seen), &connecting, NOW + 30);
            assert_eq!(
                view(&connecting, &memory, NOW + 30).title,
                "연결을 취소하는 중"
            );
            // 한참 걸려도 해제가 시작된 때부터 센다.
            memory.observe(Some(&connecting), &Observed::Pending, NOW + 50);
            assert_eq!(
                view(&Observed::Pending, &memory, NOW + 60).title,
                "연결을 취소하는 중"
            );
        }

        // 조회가 해제하는 중을 놓치고 꺼짐만 봐도 기억이 남지 않는다. 자기 취소라 알림도 없다.
        let mut memory = starting(10);
        toast(&Observed::Off, &mut memory, false, NOW);
        memory.pressed_disconnect(&Observed::Off, NOW);
        let connecting = Observed::Active(active("home", ActiveState::Connecting));
        memory.starting = false;
        memory.observe(Some(&Observed::Off), &connecting, NOW + 30);
        assert_eq!(toast(&connecting, &mut memory, false, NOW + 30), None);
        assert_eq!(
            view(&connecting, &memory, NOW + 30).title,
            "연결을 취소하는 중"
        );
        memory.observe(Some(&connecting), &Observed::Off, NOW + 40);
        assert!(memory.busy.is_none() && memory.leaving.is_none());
        assert_eq!(toast(&Observed::Off, &mut memory, false, NOW + 40), None);
        assert_eq!(
            view(&Observed::Off, &memory, NOW + 40).title,
            "VPN이 꺼져 있습니다"
        );
    }

    #[test]
    fn 닿지_않는_동안_남은_해제의_기억이_서비스_시작을_막지_않는다() {
        let connected = Observed::Active(active("home", ActiveState::Connected));
        let stopped = Observed::Unreachable(Reach::Stopped);
        let mut memory = memory();
        memory.pressed_disconnect(&connected, NOW);
        memory.observe(Some(&connected), &stopped, NOW + 1);
        // 서비스가 끝내 돌아오지 않아도 남은 기억(busy, leaving)이 버튼을 막지 않는다.
        memory.observe(Some(&stopped), &stopped, NOW + 600);
        assert!(memory.busy.is_some() && memory.leaving.is_some());
        let made = view(&stopped, &memory, NOW + 20);
        assert_eq!(made.actions[0].act, "start");
        assert!(!made.actions[0].disabled);
        assert!(made.busy.is_none());
    }

    #[test]
    fn 본_것_없이_연결이_시작되는_중이면_끝내기_전에_묻는다() {
        let starting = Memory {
            starting: true,
            ..memory()
        };
        let checking = Observed::Unreachable(Reach::Checking);
        let made = view(&checking, &starting, NOW);
        assert_eq!(made.title, "상태를 확인하는 중");
        assert_eq!(made.tray.first, "연결을 시작하는 중");
        assert_eq!(made.tray.quit.act, "askQuit");
        assert!(text(&made.sheets.quit.text).starts_with("연결은 서비스가 계속 시도합니다."));
        assert_eq!(view(&checking, &memory(), NOW).tray.quit.act, "quit");
    }

    #[test]
    fn 출구를_모르는_채_보호되지_않으면_출구_없이_그린다() {
        let made = view(&Observed::Exposed, &memory(), NOW);
        assert_eq!(made.title, "보호되지 않고 있습니다");
        assert!(made.exit_row.is_none());
        assert_eq!(made.tray.first, "보호되지 않음");
        assert_eq!(made.actions[0].argument, None);
    }

    #[test]
    fn 서비스가_답하지만_상태를_주지_못하면_풀_길을_남긴다() {
        let unstated = Observed::Unstated("차단을 확인하지 못함".into());
        let made = view(&unstated, &memory(), NOW);
        assert_eq!(made.band, "보호 여부 알 수 없음");
        let note = made.todo.as_ref().unwrap();
        assert_eq!(
            note.title.as_deref(),
            Some("서비스가 상태를 확인하지 못했습니다")
        );
        assert_eq!(
            note.detail.as_deref(),
            Some("서비스가 알린 내용: 차단을 확인하지 못함")
        );
        assert_eq!(note.text, "잠시 뒤 \"다시 확인\"을 누르세요.");
        assert_eq!(
            note.steps,
            [
                "잠시 뒤 \"다시 확인\"을 누르세요.",
                "PC를 다시 시작하세요.",
                "인터넷이 막힌 채 풀리지 않으면 \"보호 없이 인터넷 쓰기…\"로 연결과 차단을 푸세요."
            ]
        );
        assert_eq!(made.actions[1].act, "askRelease");
        let sheet = made.sheets.release.as_ref().unwrap();
        assert!(text(&sheet.text).ends_with("직접 연결을 눌러야 합니다."));
        assert_eq!(sheet.actions[1].label, "그대로 두기");
        assert_eq!(made.tray.first, "연결 상태 확인 불가");
        assert_eq!(made.tray.icon, "unknown");
        assert!(made.tray.items.iter().any(|item| item.act == "askRelease"));
        assert_eq!(made.tray.quit.act, "quit");

        // 누르면 해제하는 중, 실패하면 아는 것만 말한다.
        let mut pressed = memory();
        pressed.pressed_disconnect(&unstated, NOW);
        assert_eq!(view(&unstated, &pressed, NOW).title, "해제하는 중");
        let failed = Memory {
            failure: Some(Failure {
                kind: FailureKind::Release,
                detail: String::new(),
                lost: None,
            }),
            ..memory()
        };
        let notice = view(&unstated, &failed, NOW).failure.unwrap();
        assert_eq!(
            notice.text,
            "지금 상태는 알 수 없습니다. 잠시 뒤 다시 해 보세요."
        );
        assert_eq!(notice.steps, ["잠시 뒤 \"보호 없이 인터넷 쓰기…\"를 누르세요.", "인터넷이 막힌 채 풀리지 않으면 PC를 다시 시작한 뒤 \"보호 없이 인터넷 쓰기…\"를 누르세요.", "그래도 안 되면 사용 설명서의 손 복구 절차를 따르세요."]);

        // 알림은 확인 불가와 같은 종류다. 10초 뒤 한 번, 닿지 않는 확인 불가를 오가도 다시 내지 않는다.
        let mut memory = self::memory();
        assert!(toasts(&mut memory, &[(&unstated, NOW), (&unstated, NOW + 9)]).is_empty());
        let stopped = Observed::Unreachable(Reach::Stopped);
        assert_eq!(
            toasts(
                &mut memory,
                &[
                    (&unstated, NOW + 10),
                    (&stopped, NOW + 30),
                    (&unstated, NOW + 31)
                ]
            ),
            ["HomeVPN의 상태를 확인할 수 없습니다"]
        );
    }

    #[test]
    fn 설정_파일을_읽지_못하고_차단만_확인되면_확인_불가처럼_알린다() {
        let mut memory = memory();
        let observed = unconfigured(true);
        assert_eq!(toast(&observed, &mut memory, false, NOW), None);
        let told = toast(&observed, &mut memory, false, NOW + 10).unwrap();
        assert_eq!(told.title, "HomeVPN의 상태를 확인할 수 없습니다");
        assert_eq!(
            told.text,
            "설정 파일을 읽지 못했습니다. 지금 보호되고 있는지 알 수 없습니다."
        );
        assert_eq!(toast(&observed, &mut memory, false, NOW + 20), None);
        // 차단이 없으면 보호되지 않음의 알림 그대로다.
        let leaking = toast(&unconfigured(false), &mut memory, false, NOW + 30).unwrap();
        assert_eq!(leaking.title, "보호되지 않고 있습니다");
    }

    #[test]
    fn 실패_상자가_지워지는_때() {
        let mut memory = memory();
        let failure = |kind| Failure {
            kind,
            detail: String::new(),
            lost: None,
        };
        let checking = Observed::Unreachable(Reach::Checking);
        let stopped = Observed::Unreachable(Reach::Stopped);
        memory.observe(None, &checking, NOW);
        memory.failure = Some(failure(FailureKind::Connect));
        memory.observe(Some(&checking), &stopped, NOW);
        assert!(memory.failure.is_some());
        memory.observe(Some(&stopped), &Observed::Off, NOW);
        assert!(memory.failure.is_none());

        // 버려진 다시 연결은 꺼짐이 돼도 남고, 본문이 그 화면의 줄로 바뀐다.
        memory.failure = Some(failure(FailureKind::Reconnect));
        memory.observe(Some(&stopped), &Observed::Off, NOW);
        let notice = view(&Observed::Off, &memory, NOW).failure.unwrap();
        assert!(notice.text.contains("지금은 VPN 없이 나갑니다"));
        let connected = Observed::Active(active("home", ActiveState::Connected));
        memory.observe(Some(&Observed::Off), &connected, NOW);
        assert!(memory.failure.is_none());
    }

    /// 명세 15.6절의 두 표, 8장, 15.9절, 15.13절, 15.14절에서 옮겨 적었다(표 r7에는 트레이 칸이 없다).
    /// 행마다: 아이콘, 첫 항목, 열기와 끝내기 사이의 항목, 끝내기.
    #[test]
    fn 트레이는_상태마다_명세와_같다() {
        let open = "HomeVPN 열기";
        let quit = "앱 끝내기";
        let kept = "앱 끝내기(차단은 유지됨)…";
        let connects = "집으로 연결, 서울로 연결";
        let expected: &[(&str, &str, &str, &str, &str)] = &[
            (
                "설정 파일 없음",
                "off",
                "설정 파일 없음 · VPN 꺼짐",
                "",
                quit,
            ),
            ("꺼짐", "off", "VPN 꺼짐", connects, quit),
            (
                "연결 중(꺼짐에서 시작)",
                "working",
                "연결 중 · 인터넷 막힘 · 출구: 집",
                "",
                "앱 끝내기…",
            ),
            (
                "연결 중(그 밖에서 시작)",
                "working",
                "연결 중 · 인터넷 막힘 · 출구: 집",
                "",
                "앱 끝내기…",
            ),
            (
                "연결됨(집, 직접)",
                "protected",
                "연결됨 · 출구: 집(직접)",
                "연결 해제…",
                "앱 끝내기(연결은 유지됨)…",
            ),
            (
                "연결됨(집, 중계)",
                "protected",
                "연결됨 · 출구: 집(중계)",
                "연결 해제…",
                "앱 끝내기(연결은 유지됨)…",
            ),
            (
                "연결됨(서울)",
                "protected",
                "연결됨 · 출구: 서울",
                "연결 해제…",
                "앱 끝내기(연결은 유지됨)…",
            ),
            (
                "복구 중(집)",
                "working",
                "복구 중 · 인터넷 막힘 · 출구: 집",
                "",
                "앱 끝내기(복구는 계속됨)…",
            ),
            (
                "차단됨(집)",
                "blocked",
                "인터넷 막음 · 출구: 집",
                "우리 집으로 다시 연결",
                kept,
            ),
            (
                "차단됨(서울, 터널 응답 없음 포함)",
                "blocked",
                "인터넷 막음 · 출구: 서울",
                "서울 서버로 다시 연결",
                kept,
            ),
            (
                "취소하는 중(서울)",
                "working",
                "취소하는 중 · 출구: 서울",
                "",
                "앱 끝내기…",
            ),
            (
                "해제하는 중",
                "working",
                "해제하는 중 · 출구: 집",
                "",
                "앱 끝내기…",
            ),
            (
                "해제하는 중(차단이 없던 때)",
                "working",
                "해제하는 중 · 출구: 집",
                "",
                "앱 끝내기…",
            ),
            (
                "해제가 끝나지 않음",
                "unknown",
                "해제가 끝나지 않음 · 출구: 집",
                "",
                "앱 끝내기…",
            ),
            (
                "보호되지 않음",
                "unprotected",
                "보호되지 않음 · 출구: 집",
                "",
                "앱 끝내기…",
            ),
            (
                "확인 불가(서비스 멈춤)",
                "unknown",
                "상태 확인 불가 · 마지막으로 알려진 출구: 집",
                "",
                quit,
            ),
            (
                "확인 불가(떠 있는데 응답 없음)",
                "unknown",
                "상태 확인 불가 · 마지막으로 알려진 출구: 집",
                "",
                quit,
            ),
            (
                "확인 불가(판정 대기: 서비스가 뜨는 중, 앱을 켠 뒤 첫 답 전)",
                "unknown",
                "상태 확인 중",
                "",
                quit,
            ),
            (
                "확인 불가(서비스가 설치되지 않음)",
                "unknown",
                "서비스가 설치되지 않음",
                "",
                quit,
            ),
            (
                "꺼짐인데 막혀 있음(DISCONNECTED + killswitch_active true)",
                "blocked",
                "인터넷 막음 · VPN 꺼짐",
                "집으로 연결, 서울로 연결, 보호 없이 인터넷 쓰기…",
                kept,
            ),
            (
                "차단됨이지만 스스로 복구를 기다리는 구간(서비스의 값이 참, 집)",
                "working",
                "응답 없음 · 인터넷 막힘 · 출구: 집",
                "",
                "앱 끝내기(복구는 계속됨)…",
            ),
            (
                "꺼짐인데 막혀 있음(설정 파일이 없거나 읽지 못함)",
                "blocked",
                "인터넷 막음 · VPN 꺼짐",
                "보호 없이 인터넷 쓰기…",
                kept,
            ),
            (
                "차단됨인데 출구를 모름(BLOCKED, 출구 없음: 상태 파일을 읽지 못함)",
                "blocked",
                "인터넷 막음 · 출구 알 수 없음",
                "보호 없이 인터넷 쓰기…",
                kept,
            ),
            (
                "설정 파일을 읽지 못함(차단 있음, 연결 프로세스 있음)",
                "unknown",
                "연결 상태 확인 불가 · 차단 걸림",
                "보호 없이 인터넷 쓰기…",
                quit,
            ),
            (
                "설정 파일을 읽지 못함(차단 없음, 연결 프로세스 있음)",
                "unprotected",
                "연결 상태 확인 불가 · 차단 없음",
                "",
                quit,
            ),
            (
                "서비스가 답하지만 상태를 주지 못함(status 실패, kind 없음)",
                "unknown",
                "연결 상태 확인 불가",
                "보호 없이 인터넷 쓰기…",
                quit,
            ),
        ];
        assert_eq!(
            expected.len(),
            matrix_rows().count(),
            "표의 모든 상태를 본다"
        );
        for (name, icon, first, items, quit) in expected {
            let (observed, memory) = input(name);
            let tray = view(&observed, &memory, NOW).tray;
            let labels: Vec<&str> = tray.items.iter().map(|item| item.label.as_str()).collect();
            assert_eq!(labels[0], open, "{name}");
            assert_eq!(
                (
                    tray.icon,
                    tray.first.as_str(),
                    labels[1..].join(", ").as_str(),
                    tray.quit.label.as_str()
                ),
                (*icon, *first, *items, *quit),
                "{name}"
            );
            // 풍선 글은 Windows가 127자(UTF-16)에서 자른다. 출구를 부르는 말이 정해져 있어 넘지 않는다.
            assert!(tray.first.encode_utf16().count() < 100, "{name}");
            // 묻는 끝내기와 끝내기 확인 창의 본문이 함께 간다.
            let asks = tray.quit.act == "askQuit";
            let sheet = text(&view(&observed, &memory, NOW).sheets.quit.text);
            assert_eq!(asks, sheet != "앱을 끝냅니다.", "{name}");
        }
        let unreadable = Observed::NoConfig {
            unreadable: Some("서비스 문장".into()),
        };
        assert_eq!(
            view(&unreadable, &memory(), NOW).tray.first,
            "설정 파일을 읽지 못함 · VPN 꺼짐"
        );
        let starting = Memory {
            starting: true,
            ..memory()
        };
        let tray = view(&Observed::Off, &starting, NOW).tray;
        assert_eq!(
            (tray.icon, tray.first.as_str()),
            ("working", "연결을 시작하는 중")
        );
        assert_eq!((tray.items.len(), tray.quit.act), (1, "askQuit"));
    }

    /// 조회가 이어지는 것처럼 차례로 넣고 나온 알림의 제목을 모은다.
    fn toasts(memory: &mut Memory, steps: &[(&Observed, u64)]) -> Vec<String> {
        steps
            .iter()
            .filter_map(|(observed, at)| toast(observed, memory, false, *at))
            .map(|toast| toast.title)
            .collect()
    }

    #[test]
    fn 창이_앞에_있을_때_뜬_실패_상자는_알리지_않는다() {
        let mut memory = self::memory();
        toast(&Observed::Off, &mut memory, true, NOW);
        memory.failure = Some(Failure {
            kind: FailureKind::Connect,
            detail: String::new(),
            lost: None,
        });
        memory.told.failure_untold = true;
        assert!(toast(&Observed::Off, &mut memory, true, NOW + 1).is_none());
        // 본 것으로 친다. 뒤에 창을 닫아도 다시 알리지 않는다.
        assert!(toast(&Observed::Off, &mut memory, false, NOW + 2).is_none());
    }

    #[test]
    fn 말없이_멈춘_연결이_막힌_꺼짐으로_돌아오면_막힌_꺼짐의_알림이_나간다() {
        let blocked_off = Observed::OffBlocked(Config::Listed, Vpn::Off);
        let mut memory = self::memory();
        toast(&blocked_off, &mut memory, false, NOW);
        memory.told.connect_stopped = true;
        assert_eq!(
            toasts(
                &mut memory,
                &[(&blocked_off, NOW + 1), (&blocked_off, NOW + 2)]
            ),
            ["HomeVPN이 인터넷을 막고 있습니다"]
        );
    }

    #[test]
    fn 알림은_된_상태로_고르고_같은_상태에서는_다시_알리지_않는다() {
        let on = Observed::Active(active("home", ActiveState::Connected));
        let blocked = Observed::Active(active("home", ActiveState::Blocked));
        let connecting = Observed::Active(active("home", ActiveState::Connecting));
        let recovering = Observed::Active(active("home", ActiveState::Recovering));
        let waiting = Observed::Active(Active {
            awaiting_recovery: true,
            ..active("home", ActiveState::Blocked)
        });
        let unprotected = Observed::Active(Active {
            killswitch_active: false,
            ..active("home", ActiveState::Connected)
        });

        // 앱을 켠 첫 조회: 꺼짐과 연결됨은 알리지 않고 차단됨은 일반 문구로 알린다.
        assert!(toasts(&mut memory(), &[(&Observed::Off, NOW), (&on, NOW)]).is_empty());
        let first = toast(&blocked, &mut memory(), false, NOW).unwrap();
        assert_eq!(first.text, "다시 연결하거나 해제해야 풀립니다.");
        let lost = Observed::OffBlocked(Config::Listed, Vpn::Unknown);
        assert_eq!(
            toasts(&mut memory(), &[(&lost, NOW), (&lost, NOW + 5)]),
            ["HomeVPN이 인터넷을 막고 있습니다"]
        );

        // 본문은 직전 상태로 고른다. 연결 중에서 왔으면 제목도 다르다.
        let mut memory = memory();
        assert!(toast(&on, &mut memory, false, NOW).is_none());
        let from_on = toast(&blocked, &mut memory, false, NOW + 1).unwrap();
        assert_eq!(
            from_on.text,
            "우리 집과의 연결이 확인되지 않습니다. 다시 연결하거나 해제해야 풀립니다."
        );
        assert!(toast(&blocked, &mut memory, false, NOW + 2).is_none());
        toast(&connecting, &mut memory, false, NOW + 3);
        let failed = toast(&blocked, &mut memory, false, NOW + 4).unwrap();
        assert_eq!(failed.title, "연결하지 못해 인터넷을 막았습니다");
        assert_eq!(
            failed.text,
            "우리 집에 연결하지 못했습니다. 다시 연결하거나 해제해야 풀립니다."
        );
        assert_eq!(
            toasts(&mut memory, &[(&unprotected, NOW + 5)]),
            ["보호되지 않고 있습니다"]
        );

        // 복구를 기다리는 구간: 들어설 때 한 번, 이어서 복구 중이 되어도 다시 알리지 않는다.
        // 값이 거짓인 차단됨이 되면 차단됨 알림이 한 번만 나간다(명세 15.9절).
        let mut memory = self::memory();
        let steps = [
            (&on, NOW),
            (&waiting, NOW + 1),
            (&waiting, NOW + 2),
            (&recovering, NOW + 3),
            (&waiting, NOW + 4),
            (&blocked, NOW + 16),
            (&blocked, NOW + 17),
        ];
        assert_eq!(
            toasts(&mut memory, &steps),
            ["연결을 다시 확인하는 중", "보호를 위해 인터넷을 막았습니다"]
        );

        // 연결됨과 복구 중을 오가는 회선: 같은 종류는 60초 안에 다시 보내지 않는다.
        let mut memory = self::memory();
        let steps = [
            (&on, NOW),
            (&recovering, NOW + 1),
            (&on, NOW + 2),
            (&recovering, NOW + 3),
            (&on, NOW + 4),
            (&recovering, NOW + 61),
            (&on, NOW + 62),
        ];
        assert_eq!(
            toasts(&mut memory, &steps),
            [
                "다시 연결하는 중",
                "다시 연결됨",
                "다시 연결하는 중",
                "다시 연결됨"
            ]
        );

        // "다시 연결됨"에는 시간 제한이 없다.
        let mut memory = self::memory();
        let steps = [
            (&on, NOW),
            (&recovering, NOW + 1),
            (&on, NOW + 2),
            (&blocked, NOW + 3),
            (&on, NOW + 4),
        ];
        assert_eq!(toasts(&mut memory, &steps).last().unwrap(), "다시 연결됨");

        // 창이 앞에 있고 메인 화면이면 알리지 않지만 본 것으로 친다. 되풀이 제한의 시각은 찍지 않는다.
        let mut memory = self::memory();
        assert!(toast(&blocked, &mut memory, true, NOW).is_none());
        assert!(toast(&blocked, &mut memory, false, NOW + 1).is_none());
        let mut memory = self::memory();
        toast(&on, &mut memory, false, NOW);
        assert!(toast(&recovering, &mut memory, true, NOW + 1).is_none());
        toast(&on, &mut memory, true, NOW + 2);
        assert!(toast(&recovering, &mut memory, false, NOW + 3).is_some());
    }

    #[test]
    fn 이_앱이_시작한_일의_끝은_알리지_않는다() {
        let on = Observed::Active(active("home", ActiveState::Connected));
        let blocked = Observed::Active(active("home", ActiveState::Blocked));
        let connecting = Observed::Active(active("home", ActiveState::Connecting));
        let off = Observed::Off;

        // 차단됨 알림 뒤에 이 앱에서 누른 다시 연결의 성공은 알린다(마지막 알림이 "막았습니다"로 남지 않게).
        let mut memory = memory();
        toast(&blocked, &mut memory, false, NOW);
        memory.pressed("connect", Some("home".into()), Some(&blocked), NOW);
        assert_eq!(
            toasts(&mut memory, &[(&connecting, NOW + 1), (&on, NOW + 2)]),
            ["다시 연결됨"]
        );

        // 차단됨 알림 → 이 앱의 해제(알림 없이 꺼짐) → 새 연결: 보통의 연결이라 알리지 않는다.
        let mut memory = self::memory();
        toast(&blocked, &mut memory, false, NOW);
        memory.pressed_disconnect(&blocked, NOW);
        let steps = [
            (&Observed::Pending, NOW + 1),
            (&off, NOW + 2),
            (&connecting, NOW + 3),
            (&on, NOW + 4),
        ];
        assert!(toasts(&mut memory, &steps).is_empty());

        // 나쁜 소식 → 창이 앞인 채 연결됨: 알리지 않고 표시를 지운다. 다음 연결됨도 알리지 않는다.
        let mut memory = self::memory();
        toast(&blocked, &mut memory, false, NOW);
        assert!(toast(&on, &mut memory, true, NOW + 1).is_none());
        assert!(toasts(&mut memory, &[(&connecting, NOW + 2), (&on, NOW + 3)]).is_empty());

        // 확인 불가의 알림만 나갔으면 "연결이 확인됐습니다"(상태는 연결됨 그대로다), 그 사이 차단됨 알림이 나갔으면 "다시 연결됨".
        let unknown = Observed::Unreachable(Reach::Stopped);
        for (between, titles) in [
            (&unknown, &["연결이 확인됐습니다"][..]),
            (
                &blocked,
                &["보호를 위해 인터넷을 막았습니다", "다시 연결됨"][..],
            ),
        ] {
            let mut memory = self::memory();
            toast(&on, &mut memory, false, NOW);
            memory.unreachable_since = Some((NOW, crate::service::Health::Stopped));
            let late = NOW + UNKNOWN_TOAST_SECONDS;
            assert!(toast(&unknown, &mut memory, false, late).is_some());
            assert_eq!(
                toasts(&mut memory, &[(between, late + 1), (&on, late + 2)]),
                titles
            );
        }

        // 꺼짐 → 확인 불가(알림) → 꺼짐은 조용하고, 그 뒤의 새 연결도 조용하다.
        let mut memory = self::memory();
        toast(&off, &mut memory, false, NOW);
        memory.unreachable_since = Some((NOW, crate::service::Health::Stopped));
        let late = NOW + UNKNOWN_TOAST_SECONDS;
        assert!(toast(&unknown, &mut memory, false, late).is_some());
        let steps = [(&off, late + 1), (&connecting, late + 2), (&on, late + 3)];
        assert!(toasts(&mut memory, &steps).is_empty());

        // 창이 앞이라 나가지 않은 나쁜 소식은 표시를 세우지 않는다.
        let mut memory = self::memory();
        assert!(toast(&blocked, &mut memory, true, NOW).is_none());
        assert!(toast(&on, &mut memory, false, NOW + 1).is_none());

        // 해제의 답을 기다리는 동안 확인 불가를 거쳐 연결됨으로 돌아와도 이 앱의 해제는 잊지 않는다.
        let mut memory = self::memory();
        toast(&on, &mut memory, false, NOW);
        memory.pressed_disconnect(&on, NOW);
        memory.unreachable_since = Some((NOW, crate::service::Health::Stopped));
        toast(&unknown, &mut memory, false, late);
        let steps = [
            (&on, late + 1),
            (&Observed::Pending, late + 2),
            (&off, late + 3),
        ];
        assert_eq!(toasts(&mut memory, &steps), ["연결이 확인됐습니다"]);

        // 연결됨이 꺼지는 순간 설정 파일이 없으면 연결하라고 하지 않는다.
        let mut memory = self::memory();
        toast(&on, &mut memory, false, NOW);
        let no_config = Observed::NoConfig { unreadable: None };
        let text = toast(&no_config, &mut memory, false, NOW + 1).unwrap().text;
        assert!(text.contains("다시 연결할 수 없습니다"));
        // 막힌 꺼짐이 풀리는 순간에 없으면 "다시"가 아니다(VPN은 그 전에도 꺼져 있었다).
        let mut memory = self::memory();
        toast(
            &Observed::OffBlocked(Config::Listed, Vpn::Off),
            &mut memory,
            false,
            NOW,
        );
        let freed = toast(&no_config, &mut memory, false, NOW + 1).unwrap();
        assert_eq!(freed.title, "인터넷 차단이 풀렸습니다");
        assert!(freed.text.contains("문제가 있어 연결할 수 없습니다"));

        // 이 앱이 보낸 해제의 끝은 알리지 않고, 다른 곳의 해제로 꺼지면 알린다.
        memory.pressed_disconnect(&on, NOW + 5);
        assert!(toasts(
            &mut memory,
            &[(&Observed::Pending, NOW + 6), (&off, NOW + 7)]
        )
        .is_empty());
        let mut memory = self::memory();
        let steps = [
            (&on, NOW),
            (&Observed::Pending, NOW + 1),
            (&off, NOW + 2),
            (&off, NOW + 3),
        ];
        assert_eq!(toasts(&mut memory, &steps), ["VPN이 꺼졌습니다"]);

        // 해제하는 중을 못 보고 바로 꺼져도 이 앱이 보낸 해제는 알리지 않는다.
        let mut memory = self::memory();
        toast(&on, &mut memory, false, NOW);
        memory.pressed_disconnect(&on, NOW);
        assert!(toast(&off, &mut memory, false, NOW + 1).is_none());

        // 막혀 있다가 다른 곳의 해제로 꺼짐: 막힌 꺼짐이면 차단이 풀렸다고, 출구를 모르는 차단됨이면 꺼졌다고 알린다.
        // 해제하는 중을 봤든 못 봤든 같다. 이 앱이 보낸 해제면 알리지 않는다.
        let blocked_off = Observed::OffBlocked(Config::Listed, Vpn::Off);
        let lost = Observed::OffBlocked(Config::Listed, Vpn::Unknown);
        for (from, title) in [
            (&blocked_off, "인터넷 차단이 풀렸습니다"),
            (&lost, "VPN이 꺼졌습니다"),
        ] {
            let mut memory = self::memory();
            toast(from, &mut memory, false, NOW);
            assert_eq!(toasts(&mut memory, &[(&off, NOW + 1)]), [title]);
            let mut memory = self::memory();
            toast(from, &mut memory, false, NOW);
            let steps = [(&Observed::Pending, NOW + 1), (&off, NOW + 2)];
            assert_eq!(toasts(&mut memory, &steps), [title]);
            let mut memory = self::memory();
            toast(from, &mut memory, false, NOW);
            memory.pressed_disconnect(from, NOW);
            assert!(toasts(&mut memory, &steps).is_empty());
        }

        // 보호되지 않음에서 꺼진 것은 알리지 않는다. 꺼질 때 설정 파일이 없어도 꺼진 것은 알린다.
        let unprotected = Observed::Active(Active {
            killswitch_active: false,
            ..active("home", ActiveState::Connected)
        });
        let mut memory = self::memory();
        toast(&unprotected, &mut memory, false, NOW);
        assert!(toast(&off, &mut memory, false, NOW + 1).is_none());
        let mut memory = self::memory();
        toast(&on, &mut memory, false, NOW);
        let no_config = Observed::NoConfig { unreadable: None };
        let steps = [(&no_config, NOW + 1), (&off, NOW + 2)];
        assert_eq!(toasts(&mut memory, &steps), ["VPN이 꺼졌습니다"]);

        // 사이에 확인 불가가 끼어도 그 전에 알려진 상태로 본다. 꺼짐 → 확인 불가 → 꺼짐은 알리지 않는다.
        let unknown = Observed::Unreachable(Reach::Stopped);
        let mut memory = self::memory();
        let steps = [
            (&on, NOW),
            (&unknown, NOW + 1),
            (&off, NOW + 2),
            (&unknown, NOW + 3),
            (&off, NOW + 4),
        ];
        assert_eq!(toasts(&mut memory, &steps), ["VPN이 꺼졌습니다"]);

        // 버려진 다시 연결: 이 앱이 보낸 해제이지만 바란 결과가 아니라서 알린다(명세 15.12절).
        let mut memory = self::memory();
        toast(&on, &mut memory, false, NOW);
        memory.pressed_disconnect(&on, NOW);
        toast(&Observed::Pending, &mut memory, false, NOW + 1);
        memory.failure = Some(Failure {
            kind: FailureKind::Reconnect,
            detail: String::new(),
            lost: None,
        });
        assert_eq!(
            toasts(&mut memory, &[(&off, NOW + 2)]),
            ["VPN이 꺼졌습니다"]
        );

        // 해제 뒤에 보낸 연결이 거부돼 꺼진 채 남아도 알린다. 한 번만.
        let mut memory = self::memory();
        toast(&off, &mut memory, false, NOW);
        memory.told.reconnect_refused = true;
        assert_eq!(
            toasts(&mut memory, &[(&off, NOW + 1), (&off, NOW + 2)]),
            ["VPN이 꺼졌습니다"]
        );

        // 그 버튼이 실제로 있는 화면(보호되지 않음)에서도 같다.
        let leaking = Observed::Active(Active {
            killswitch_active: false,
            ..active("home", ActiveState::Connected)
        });
        let mut memory = self::memory();
        toast(&leaking, &mut memory, false, NOW);
        memory.pressed_disconnect(&leaking, NOW);
        toast(&Observed::Pending, &mut memory, false, NOW + 1);
        memory.failure = Some(Failure {
            kind: FailureKind::Reconnect,
            detail: String::new(),
            lost: None,
        });
        assert_eq!(
            toasts(&mut memory, &[(&off, NOW + 2)]),
            ["VPN이 꺼졌습니다"]
        );

        // 기다리기를 그만둔 해제: 넘어갈 때 한 번, 나중에 끝나면 꺼짐을 알린다.
        let mut memory = self::memory();
        toast(&on, &mut memory, false, NOW);
        memory.pressed_disconnect(&on, NOW);
        memory.observe(Some(&on), &Observed::Pending, NOW);
        let late = NOW + late_seconds(&memory) + 1;
        let steps = [
            (&Observed::Pending, NOW + 1),
            (&Observed::Pending, late),
            (&Observed::Pending, late + 1),
            (&off, late + 2),
        ];
        assert_eq!(
            toasts(&mut memory, &steps),
            ["해제가 끝나지 않았습니다", "VPN이 꺼졌습니다"]
        );
    }

    #[test]
    fn 확인_불가는_이어질_때_한_번만_알린다() {
        let mut memory = memory();
        let unknown = Observed::Unreachable(Reach::Stopped);
        memory.unreachable_since = Some((NOW, crate::service::Health::Stopped));
        let steps = [
            (&unknown, NOW + 1),
            (&unknown, NOW + UNKNOWN_TOAST_SECONDS),
            (&unknown, NOW + 60),
        ];
        assert_eq!(
            toasts(&mut memory, &steps),
            ["HomeVPN의 상태를 확인할 수 없습니다"]
        );
        // 서비스가 떠 있는데 답이 없을 때는 화면의 판정(응답 없음)이 난 뒤에 알린다.
        let mut waiting = self::memory();
        waiting.unreachable_since = Some((NOW, crate::service::Health::Running));
        let steps = [
            (
                &Observed::Unreachable(Reach::Checking),
                NOW + UNKNOWN_TOAST_SECONDS,
            ),
            (
                &Observed::Unreachable(Reach::Hung),
                NOW + UNKNOWN_TOAST_SECONDS + 1,
            ),
        ];
        assert!(toast(steps[0].0, &mut waiting, false, steps[0].1).is_none());
        assert!(toast(steps[1].0, &mut waiting, false, steps[1].1).is_some());
        let missing = Observed::Unreachable(Reach::NotInstalled);
        memory.told.unknown = false;
        let text = toast(&missing, &mut memory, false, NOW + 61).unwrap().text;
        assert!(text.starts_with("서비스가 설치돼 있지 않습니다."));
    }

    #[test]
    fn 다시_연결을_기다리는_동안에도_해제는_누를_수_있다() {
        let blocked = Observed::Active(active("home", ActiveState::Blocked));
        let mut memory = memory();
        memory.pressed("connect", Some("home".into()), Some(&blocked), NOW);
        let view = view(&blocked, &memory, NOW);
        let disabled: Vec<(&str, bool)> = view
            .actions
            .iter()
            .map(|action| (action.act, action.disabled))
            .collect();
        assert_eq!(disabled, [("connect", false), ("askRelease", false)]);
        assert!(view.exit_row.unwrap().pick.unwrap().disabled);
    }

    #[test]
    fn 값의_형식() {
        let times = [
            (0, "방금"),
            (4, "방금"),
            (5, "5초 전"),
            (59, "59초 전"),
            (60, "1분 전"),
            (3599, "59분 전"),
            (3600, "1시간 전"),
            (86399, "23시간 전"),
            (86400, "1일 전"),
        ];
        for (seconds, expected) in times {
            assert_eq!(ago(seconds), expected);
        }
        let amounts = [
            (0, "1KB 미만"),
            (999, "1KB 미만"),
            (1000, "1KB"),
            (48_000_000, "48MB"),
            (48_940_000, "48.9MB"),
            (99_940_000, "99.9MB"),
            (99_960_000, "100MB"),
            (100_400_000, "100MB"),
            (999_600_000, "1GB"),
            (1_200_000_000, "1.2GB"),
            (5_000_000_000_000, "5000GB"),
        ];
        for (bytes, expected) in amounts {
            assert_eq!(amount(bytes), expected);
        }
    }

    #[test]
    fn 출구가_하나뿐이면_칸이_하나고_바꾸기가_없다() {
        let single = Memory {
            exits: vec![Exit {
                name: "home".into(),
                kind: Some(Kind::Home),
            }],
            ..Memory::default()
        };
        let off = view(&Observed::Off, &single, NOW);
        let cards = off.cards.unwrap();
        assert_eq!(cards.title, "출구");
        let cards = cards.items;
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].action.name.as_deref(), Some("집으로 연결"));
        let connected = Observed::Active(active("home", ActiveState::Connected));
        let view = view(&connected, &single, NOW);
        assert_eq!(view.exit_row.unwrap().pick, None);
        assert_eq!(view.sheets.pick, None);
    }

    #[test]
    fn 같은_종류의_출구가_둘이면_앱에서_연결하지_않는다() {
        let mut memory = memory();
        memory.exits.push(Exit {
            name: "home-2".into(),
            kind: Some(Kind::Home),
        });
        let off = view(&Observed::Off, &memory, NOW);
        assert_eq!(off.cards, None);
        assert_eq!(
            off.todo.unwrap().title.as_deref(),
            Some("이 설정은 앱에서 연결할 수 없습니다")
        );
        // 명령줄로 연결된 상태는 그대로 보이고, 어느 출구인지는 설정의 이름으로 가른다.
        let connected = Observed::Active(active("home-2", ActiveState::Connected));
        let view = view(&connected, &memory, NOW);
        assert_eq!(view.title, "우리 집으로 연결됨");
        assert_eq!(view.exit_row.unwrap().description, "home-2");
        assert_eq!(view.actions[0].label, "연결 해제");
    }

    #[test]
    fn 출구를_모르면_연결_상세에_그림_대신_한_줄만_둔다() {
        let detail = view(&Observed::Off, &Memory::default(), NOW).detail;
        assert_eq!(detail.route, None);
        assert_eq!(detail.route_note, Some("VPN 꺼짐"));
        assert_eq!(detail.sections[0].rows[0], row("출구", "-"));
        assert_eq!(detail.sections.len(), 2);
    }
}
