#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(all(feature = "fake", not(debug_assertions)))]
compile_error!("가짜 서비스(fake)는 릴리스 빌드에 넣지 않는다");

// 가짜 파이프에 붙는 길(파이프 이름 바꾸기)도 릴리스 빌드에는 없다.
#[cfg(all(feature = "dev-pipe", not(debug_assertions)))]
compile_error!("개발용 파이프(dev-pipe)는 릴리스 빌드에 넣지 않는다");

#[cfg(feature = "fake")]
mod fake;
mod memory;
#[cfg(any(test, not(feature = "fake")))]
mod pipe;
mod registry;
mod service;
mod shell;
mod view;

use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};

use memory::{Accepted, Failure, FailureKind, Lost, Memory, Stopped};
use service::{ActiveState, Exits, Health, Refused, Reply, Unreachable};
use view::{Config, Observed, Reach, View, Vpn};

/// 연결·복구·해제 중과 서비스가 답하지 않을 때의 조회 주기. 지난 시간 표시도 이 주기로 다시 계산한다.
const TICK: Duration = Duration::from_secs(1);
/// 그 밖의 상태의 조회 주기(TICK의 배수).
const SLOW_POLL_TICKS: u32 = 5;
/// 서비스는 0.5초 안에 다시 물으면 같은 답을 준다. 새 답을 받으려면 그보다 길게 쉰다.
const FRESH_ANSWER_WAIT: Duration = Duration::from_millis(600);
/// 해제의 답을 "끝나지 않음"의 시간보다 더 기다리는 시간. 서비스가 연결의 시작을 마치는 데 걸리는 가장 긴 시간(80초)보다 길다.
/// 연결의 답을 기다리는 시간과 같게 둔다(같은 시작을 기다린다).
const RELEASE_ANSWER_MARGIN_SECONDS: u64 = 95;

/// 실패한 해제가 어떤 해제였는지.
#[derive(Clone, Copy)]
struct Release {
    /// 연결을 시작하는 중에 누른 취소.
    cancel: bool,
    /// "해제 후 다시 연결"의 해제. 실패하면 예약한 연결이 버려진다.
    then_connect: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Sent {
    Connect,
    Disconnect,
    Start,
}

enum Message {
    Act {
        name: String,
        argument: Option<String>,
    },
    /// 보낸 명령에 서비스가 답했거나, 답을 기다리기를 그만뒀다.
    Done(Sent, Result<(), Refused>),
    Asked(Asked),
    /// 사용 설명서를 열었는지.
    Guide(bool),
}

/// 조회 한 번에 서비스에서 받아 온 것. 받아 오는 일은 따로 돌아(느린 서비스가 조작과 화면을 막지 않는다)
/// 답만 작업 스레드로 보낸다.
struct Asked {
    status: Result<Reply, Unreachable>,
    /// 출구 목록이 필요할 때만 묻는다.
    exits: Option<Result<Exits, Unreachable>>,
    /// 닿지 못했을 때만 본다.
    health: Option<Health>,
}

/// 서비스가 차단표가 없다고 답했다. 진행 중(pending)의 답에는 이 값이 없다.
fn without_rules(reply: &Reply) -> bool {
    match reply {
        Reply::Off { killswitch_active }
        | Reply::BlockedUnknown { killswitch_active }
        | Reply::Unconfigured {
            killswitch_active, ..
        } => !killswitch_active,
        Reply::Active(active) => !active.killswitch_active,
        Reply::Starting | Reply::Pending | Reply::Unstated(_) => false,
    }
}

/// 조회한 상태가 명령을 보낼 때 보던 것과 같다. 진행 표시(busy)를 보지 않으므로
/// 그 사이 누른 "서비스 시작"이 판정을 바꾸지 못한다.
fn unchanged(observed: Option<&Observed>, pressed_on: &str) -> bool {
    observed.map(view::key).as_deref() == Some(pressed_on)
}

/// 끝난 명령의 실패를 상자로 알릴지. 알리는 것이 기본이고 알리지 않는 경우만 적는다
/// (화면이 조용히 돌아가지 않는다, 명세 15.4절). observed는 명령 뒤에 다시 조회한 상태다.
/// reached: 그 조회에 서비스가 답했다. pressed: 답을 받지 못한 명령에서, 상태가 누른 때와 같다.
fn tells(
    observed: Option<&Observed>,
    reached: bool,
    sent: Sent,
    refused: &Refused,
    pressed: bool,
    starting: bool,
    connect_exit: &str,
) -> bool {
    match (observed, sent) {
        // 시작을 청한 서비스가 닿으면 바라던 결과다.
        (_, Sent::Start) => !reached,
        // 닿지 않으면 확인 불가 화면이, 해제하는 중이면 그 화면이 스스로 말한다.
        _ if !reached => false,
        (Some(Observed::Pending), _) => false,
        // 이미 꺼져 있으면 해제·취소는 바라던 결과다. 연결을 시작하는 중의 꺼짐은 보던 화면일 뿐이다.
        (Some(Observed::Off | Observed::NoConfig { .. }), Sent::Disconnect) if !starting => false,
        // 이미 그 출구로 연결돼 있거나 연결하는 중이면 연결은 바라던 결과다.
        (Some(Observed::Active(active)), Sent::Connect)
            if active.exit == connect_exit
                && matches!(
                    active.state,
                    ActiveState::Connecting | ActiveState::Connected
                ) =>
        {
            false
        }
        // 답을 받지 못한 명령은 상태가 누른 때와 같을 때만 알린다(명세 15.12절).
        _ => *refused != Refused::Unknown || (pressed && !starting),
    }
}

fn ask(fresh: bool, already_without_rules: bool, exits_unknown: bool) -> Asked {
    if fresh {
        sleep(FRESH_ANSWER_WAIT);
    }
    let mut status = service::status();
    // 관리자 창의 해제나 서비스가 다시 뜨는 순간과 겹치면 차단만 먼저 지워진 때를 볼 수 있고,
    // 서비스가 방화벽 엔진을 열지 못해도 "없음"으로 온다. 어느 상태든 차단 없음을 처음 보면
    // 바로 한 번 더 물어 같을 때 그렇게 그린다.
    let unprotected = status.as_ref().is_ok_and(without_rules);
    if unprotected && !already_without_rules {
        sleep(FRESH_ANSWER_WAIT);
        status = service::status();
    }
    let exits = match &status {
        Ok(Reply::Off { .. } | Reply::BlockedUnknown { .. }) => true,
        // 설정 파일을 읽지 못하면 출구 목록도 오지 않는다.
        Ok(Reply::Unconfigured { .. }) => false,
        // 상태를 주지 못하는 동안의 화면에는 출구가 없다.
        Ok(Reply::Unstated(_)) => false,
        // exits는 어느 상태에서나 답한다. "최대 N초"의 N을 모르면 연결된 채로도 묻는다.
        Ok(_) => exits_unknown,
        Err(_) => false,
    }
    .then(service::exits);
    let unreachable = status.is_err() || matches!(exits, Some(Err(_)));
    Asked {
        status,
        exits,
        health: unreachable.then(service::health),
    }
}

struct Shared {
    messages: Sender<Message>,
    latest: Arc<Mutex<View>>,
}

#[cfg(test)]
thread_local! {
    /// 시험의 시계. Worker의 흐름을 스레드 없이 돌릴 때 쓴다.
    static CLOCK: std::cell::Cell<u64> = const { std::cell::Cell::new(1000) };
}

#[cfg(test)]
fn now() -> u64 {
    CLOCK.with(std::cell::Cell::get)
}

#[cfg(not(test))]
fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// 답 없는 명령을 알릴지의 증거. 보낼 때 정해 두고 판정 때의 기억(진행 표시, 해제하는 중)에 기대지 않는다.
/// 그 기억은 그 사이 누른 "서비스 시작"이 바꿀 수 있다.
#[derive(Clone, Default)]
struct Pressed {
    /// 보던 상태(view::key).
    on: String,
    /// 보던 것이 차단됨이었다.
    blocked: bool,
    /// 연결을 시작하는 중에 누른 취소다. 서비스가 시작을 마친 뒤의 상태는 누른 때와 다르다.
    waited_start: bool,
}

/// 서비스의 답에 차단이 있고 연결됨이 아니다.
fn blocked_unconnected(observed: &Observed) -> bool {
    match observed {
        Observed::Active(active) => {
            active.killswitch_active && active.state != ActiveState::Connected
        }
        Observed::OffBlocked(..) => true,
        Observed::Unconfigured {
            killswitch_active, ..
        } => *killswitch_active,
        _ => false,
    }
}

/// 설치 프로그램이 앱과 같은 폴더에 넣는 사용 설명서. 인터넷이 막혔을 때 찾는 글이라 웹 주소를 열지 않는다.
const GUIDE_FILE: &str = "사용 설명서.html";

/// 실행 파일만 받은 경우에는 없다.
fn guide_file() -> Option<std::path::PathBuf> {
    let path = std::env::current_exe().ok()?.with_file_name(GUIDE_FILE);
    path.is_file().then_some(path)
}

/// 이 종류의 파일에 정해진 프로그램으로 연다. 여는 프로그램이 늦으면 그만큼 기다린다.
fn open_file(path: &std::path::Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::Com::{
        CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
    };
    use windows_sys::Win32::UI::Shell::{
        ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW,
    };
    let file: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut request = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        // 부른 스레드가 곧 끝나므로 다 열 때까지 돌아오지 않게 하고, Windows의 오류 창 대신 앱의 한 줄로 알린다.
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpFile: file.as_ptr(),
        nShow: 1, // SW_SHOWNORMAL
        ..Default::default()
    };
    // SAFETY: 크기를 채운 구조체이고, 0으로 끝나는 경로는 호출이 끝날 때까지 살아 있다. COM은 성공한 초기화만 같은
    // 스레드에서 되돌린다.
    unsafe {
        // 여는 프로그램에 따라 COM이 필요하다. 이미 다른 방식으로 준비된 스레드면 실패하지만 그대로 열 수 있다.
        let prepared = CoInitializeEx(
            std::ptr::null(),
            (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
        ) >= 0;
        let opened = ShellExecuteExW(&mut request) != 0;
        if prepared {
            CoUninitialize();
        }
        opened
    }
}

/// 서비스의 답을 모아 화면 값을 만든다. 조회도 명령도 따로 보내고 답을 메시지로 받는다.
struct Worker {
    latest: Arc<Mutex<View>>,
    messages: Sender<Message>,
    memory: Memory,
    observed: Option<Observed>,
    /// 조회의 답을 기다리는 중이다. 앞의 조회가 끝나기 전에 다음 조회를 보내지 않는다.
    asking: bool,
    /// 기다리는 조회는 명령이 끝나기 전에 나간 것이다. 답이 오면 버리고 다시 묻는다.
    stale: bool,
    /// 연결이나 서비스 시작을 보냈고 그 결과를 아직 반영하지 않았다.
    commanding: bool,
    /// 해제를 보냈고 그 결과를 아직 반영하지 않았다. 연결의 답을 기다리는 중에도 해제는 보낸다.
    releasing: bool,
    /// 보낸 해제가 연결의 취소였다. 답이 오기 전에 상태가 바뀌어도 상자의 말("취소하지 못했습니다")이 바뀌지 않게 보낼 때 정한다.
    release_is_cancel: bool,
    /// 마지막으로 화면 값을 낼 때 메인 화면이 앞에 보이고 있었는지.
    foreground: bool,
    /// 마지막 박자에 창이 보이고 있었는지(초점은 보지 않는다).
    visible: bool,
    /// 보낸 연결의 출구. 거부됐는데 이미 그 출구로 연결돼 있으면 알리지 않는다.
    connect_exit: String,
    /// 보낸 연결이 "해제 후 다시 연결"의 뒤쪽이다. 거부돼 꺼진 채 남으면 알림도 보낸다(명세 15.12절).
    reconnecting: bool,
    /// 닿지 않는 동안 끝난 명령의 실패. 처음 닿은 조회에서 알릴지 가른다.
    deferred: Vec<(Sent, Refused, Release, Pressed)>,
    /// 명령을 보낼 때의 증거. 명령의 결과와 함께 간다.
    command_pressed: Pressed,
    release_pressed: Pressed,
    /// 끝난 명령. 그 뒤의 조회를 보고 반영한다(실패 상자는 다시 조회한 상태로 고른다).
    settling: Vec<(Sent, Result<(), Refused>, Pressed)>,
    /// "해제 후 다시 연결": 해제가 끝나 꺼짐을 보면 이 출구로 연결을 보낸다.
    then_connect: Option<String>,
    /// 그 예약을 누른 때. 해제가 "끝나지 않음"이 되는 시간을 넘기면 예약을 버린다.
    then_connect_since: u64,
}

impl Worker {
    fn new(messages: Sender<Message>, latest: Arc<Mutex<View>>) -> Worker {
        Worker {
            latest,
            messages,
            memory: Memory {
                autostart: registry::autostart(),
                ..Memory::default()
            },
            observed: None,
            asking: false,
            stale: false,
            commanding: false,
            releasing: false,
            release_is_cancel: false,
            foreground: false,
            visible: false,
            connect_exit: String::new(),
            reconnecting: false,
            deferred: Vec::new(),
            command_pressed: Pressed::default(),
            release_pressed: Pressed::default(),
            settling: Vec::new(),
            then_connect: None,
            then_connect_since: 0,
        }
    }

    fn run(mut self, app: AppHandle, messages: Receiver<Message>) {
        let mut ticks_since_poll = 0;
        self.ask(false);
        loop {
            match messages.recv_timeout(TICK) {
                Ok(message) => {
                    let always = match message {
                        Message::Act { name, argument } => {
                            self.act(&name, argument);
                            // 설명서를 여는 동안 남는 실패 상자를 같은 값으로 다시 그리면 화면 낭독기가 또 읽는다.
                            name != "openGuide"
                        }
                        Message::Done(sent, result) => {
                            self.done(sent, result);
                            false
                        }
                        Message::Asked(asked) => self.answered(asked),
                        Message::Guide(opened) => {
                            self.guide_opened(opened);
                            false
                        }
                    };
                    self.publish(&app, always);
                }
                Err(RecvTimeoutError::Timeout) => {
                    #[cfg(feature = "fake")]
                    if let Some(label) = fake::take_tray() {
                        shell::press(&app, &label);
                    }
                    ticks_since_poll += 1;
                    // 숨어 있던 창은 느린 주기만큼 묵은 화면일 수 있다. 다시 보이면 바로 묻는다.
                    let shown = self.shown(shell::visible(&app));
                    if shown || self.fast() || ticks_since_poll >= SLOW_POLL_TICKS {
                        self.ask(false);
                        ticks_since_poll = 0;
                    }
                    self.publish(&app, false);
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    /// 창이 보이는지를 적고, 숨어 있다가 이제 보이게 됐는지 답한다.
    fn shown(&mut self, visible: bool) -> bool {
        let shown = visible && !self.visible;
        self.visible = visible;
        shown
    }

    fn fast(&self) -> bool {
        // 받아들여진 연결이 어찌 됐는지 가르는 동안에도 자주 묻는다.
        if self.commanding
            || self.releasing
            || self.memory.busy.is_some()
            || self.memory.starting
            || self.memory.accepted.is_some()
        {
            return true;
        }
        // 막혔다고 말하는 화면을 보고 있으면 앱 밖에서 풀린 차단을 늦지 않게 보인다.
        if self.visible && self.observed.as_ref().is_some_and(blocked_unconnected) {
            return true;
        }
        match &self.observed {
            Some(Observed::Active(active)) => {
                active.awaiting_recovery
                    || matches!(
                        active.state,
                        ActiveState::Connecting | ActiveState::Recovering
                    )
            }
            Some(Observed::Pending | Observed::Unreachable(_)) | None => true,
            Some(
                Observed::Off
                | Observed::OffBlocked(..)
                | Observed::NoConfig { .. }
                | Observed::Exposed
                | Observed::Unconfigured { .. }
                | Observed::Unstated(_),
            ) => false,
        }
    }

    /// 명령 뒤에는 화면이 같아도 보낸다.
    fn publish(&mut self, app: &AppHandle, always: bool) {
        let Some(observed) = &self.observed else {
            return;
        };
        let now = now();
        let made = view::view(observed, &self.memory, now);
        // 창이 숨어 있어도 트레이는 따라간다. 알림보다 먼저 바꾼다.
        shell::update(app, &made.tray, registry::light_taskbar());
        {
            let mut latest = self.latest.lock().unwrap();
            if always || *latest != made {
                *latest = made;
                let _ = app.emit("view", &*latest);
            }
        }
        self.foreground = shell::foreground(app);
        if let Some(toast) = view::toast(observed, &mut self.memory, self.foreground, now) {
            shell::notify(app, &toast);
        }
    }

    /// 명령이 끝났다. 그 뒤의 상태를 조회해 함께 반영한다.
    fn done(&mut self, sent: Sent, result: Result<(), Refused>) {
        let pressed = match sent {
            Sent::Disconnect => self.release_pressed.clone(),
            Sent::Connect | Sent::Start => self.command_pressed.clone(),
        };
        self.settling.push((sent, result, pressed));
        self.ask(true);
    }

    /// fresh: 명령이 끝난 뒤의 상태를 본다. 서비스가 앞의 답을 되풀이하지 않게 쉬었다 묻는다.
    fn ask(&mut self, fresh: bool) {
        if self.asking {
            self.stale |= fresh;
            return;
        }
        self.asking = true;
        let already_without_rules = match &self.observed {
            Some(Observed::Active(seen)) => !seen.killswitch_active,
            Some(Observed::Unconfigured {
                killswitch_active, ..
            }) => !killswitch_active,
            Some(Observed::Off | Observed::NoConfig { .. } | Observed::Exposed) => true,
            Some(
                Observed::OffBlocked(..)
                | Observed::Pending
                | Observed::Unreachable(_)
                | Observed::Unstated(_),
            )
            | None => false,
        };
        let exits_unknown =
            self.memory.exits.is_empty() || self.memory.connect_timeout_seconds.is_none();
        // 시험은 서비스에 묻지 않는다. 답을 answered에 직접 넣는다.
        if cfg!(test) {
            return;
        }
        let messages = self.messages.clone();
        std::thread::spawn(move || {
            let asked = ask(fresh, already_without_rules, exits_unknown);
            let _ = messages.send(Message::Asked(asked));
        });
    }

    /// 끝난 명령을 반영했으면 참이다.
    fn answered(&mut self, asked: Asked) -> bool {
        self.asking = false;
        if std::mem::take(&mut self.stale) {
            self.ask(true);
            return false;
        }
        let mut refusals = Vec::new();
        for (sent, result, pressed) in std::mem::take(&mut self.settling) {
            match sent {
                Sent::Disconnect => self.releasing = false,
                Sent::Connect | Sent::Start => self.commanding = false,
            }
            // 연결의 답을 기다리다 누른 해제가 아직 진행 중이면 화면의 기억은 그 해제의 것이다.
            if sent != Sent::Disconnect && self.releasing {
                continue;
            }
            // 실패하면 예약이 지워진다(forget). 그 전에 어떤 해제였는지 적어 둔다.
            let release = Release {
                cancel: sent == Sent::Disconnect && self.release_is_cancel,
                then_connect: sent == Sent::Disconnect && self.then_connect.is_some(),
            };
            match &result {
                // 받아들여진 해제는 다른 상태를 볼 때까지 "해제하는 중"으로 둔다
                // (끝난 해제 뒤에 "보호 중"을 다시 그리지 않는다).
                Ok(()) if sent == Sent::Disconnect => {
                    // 맡긴 취소가 받아들여졌다. 이제부터는 여느 해제처럼 다른 상태를 보면 거둔다.
                    if let Some(leaving) = &mut self.memory.leaving {
                        leaving.waited_start = false;
                    }
                }
                // 답을 받지 못했다. 누른 때의 기억을 두고 조회한 상태가 그때와 같은지 본다.
                Err(Refused::Unknown) => {}
                // 다시 조회한 상태가 그대로면 버튼이 되살아난다
                // (차단됨에서 누른 다시 연결이 곧바로 차단됨으로 돌아온 경우에 해제를 누를 수 있어야 한다).
                Ok(()) => {
                    self.memory.busy = None;
                    self.memory.accepted =
                        (sent == Sent::Connect).then(|| Accepted::at(now(), pressed.blocked));
                }
                Err(_) => {
                    self.memory.busy = None;
                    self.forget(sent);
                }
            }
            if let Err(refused) = result {
                refusals.push((sent, refused, release, pressed));
            }
        }
        self.seen(asked);
        // 서비스에 닿지 않는 동안에는 가르지 않는다. 처음 닿은 조회의 상태로 가른다
        // (서비스가 죽었다 다시 떠 그대로이면 명령이 되지 않은 것을 알려야 한다).
        let mut waiting = std::mem::take(&mut self.deferred);
        waiting.extend(refusals);
        for (sent, refused, release, pressed) in waiting {
            if !self.memory.unanswered || sent == Sent::Start {
                self.refused(sent, refused, release, &pressed);
            } else {
                self.deferred.push((sent, refused, release, pressed));
            }
        }
        true
    }

    fn refused(&mut self, sent: Sent, refused: Refused, release: Release, pressed: &Pressed) {
        let stopped = match (sent, release) {
            (Sent::Connect, _) => Stopped::Connect,
            (_, Release { cancel: true, .. }) => Stopped::Cancel,
            (
                _,
                Release {
                    then_connect: true, ..
                },
            ) => Stopped::ReleaseThenConnect,
            (_, _) => Stopped::Release,
        };
        let kind = match (&refused, sent) {
            (Refused::Busy, _) => FailureKind::Busy,
            (Refused::NotHeld(_), Sent::Connect | Sent::Disconnect) => {
                FailureKind::NotHeld(stopped)
            }
            (Refused::NotConfirmed(_), Sent::Connect | Sent::Disconnect) => {
                FailureKind::NotConfirmed(stopped)
            }
            // "해제 후 다시 연결"의 연결이 거부됐다. 해제는 끝났으니 "상태는 그대로"가 아니다. 버려진 다시 연결처럼 말한다(명세 15.12절).
            (Refused::Failed(_) | Refused::NoConfig(_) | Refused::Stale(_), Sent::Connect)
                if self.reconnecting =>
            {
                FailureKind::ReconnectRefused
            }
            (Refused::NoConfig(_), Sent::Connect) => FailureKind::ConnectConfig,
            (_, Sent::Connect) => FailureKind::Connect,
            (_, Sent::Disconnect) if release.cancel => FailureKind::Cancel,
            (_, Sent::Disconnect) => FailureKind::Release,
            (Refused::Disabled(_), Sent::Start) => FailureKind::StartDisabled,
            (_, Sent::Start) => FailureKind::Start,
        };
        // 답을 받지 못한 명령은 조회한 상태가 누른 때와 같은지로 가른다.
        // 시작을 기다린 늦은 취소는 상태가 달라져도 알린다.
        let pressed = refused != Refused::Unknown
            || unchanged(self.observed.as_ref(), &pressed.on)
            || pressed.waited_start;
        // 답 없이 끝난 명령의 진행 표시를 거둔다. 다른 명령의 것은 두고.
        if refused == Refused::Unknown
            && matches!(&self.memory.busy, Some(busy) if busy.release == (sent == Sent::Disconnect))
        {
            self.memory.busy = None;
        }
        let tell = tells(
            self.observed.as_ref(),
            !self.memory.unanswered,
            sent,
            &refused,
            pressed,
            self.memory.starting,
            &self.connect_exit,
        ) || self.busy_unseen(sent, &refused);
        // 해제가 실패해 예약한 연결이 버려졌다. 꺼짐이나 해제하는 중이라 해제의 실패는 말하지 않아도
        // 버려진 연결은 말한다(누른 "해제 후 다시 연결"이 말없이 사라지지 않게).
        let dropped = release.then_connect && !tell && refused != Refused::Unknown;
        // 까닭 없는 실패로 답했는데 꺼졌고 차단도 없다. 해제는 됐지만 서비스의 글(누른 해제가 되돌려질 수
        // 있다는 경고)은 보여야 한다(디자인 잠정안 3.12). 알림은 꺼짐의 알림이 맡는다.
        // 답보다 먼저 버려진 예약의 상자(seen)가 떠 있으면 덮지 않는다.
        let told_dropped = matches!(
            &self.memory.failure,
            Some(failure) if failure.kind == FailureKind::Reconnect
        );
        let untidy = !tell
            && !dropped
            && sent == Sent::Disconnect
            && matches!(refused, Refused::Failed(_))
            && matches!(
                &self.observed,
                Some(Observed::Off | Observed::NoConfig { .. })
            );
        // 그 상자에는 서비스의 글만 싣는다.
        if let (true, true, Refused::Failed(detail), Some(failure)) =
            (untidy, told_dropped, &refused, &mut self.memory.failure)
        {
            failure.detail.clone_from(detail);
        }
        let untidy = untidy && !told_dropped;
        let (tell, kind) = if dropped {
            (true, FailureKind::Reconnect)
        } else if untidy {
            (true, FailureKind::Untidy(release.cancel))
        } else {
            (tell, kind)
        };
        if tell && refused == Refused::Unknown {
            // 서비스에서는 명령이 계속되고 있을 수 있다. 다시 보내지 않는다.
            // 상자를 띄우면 이 앱의 해제는 끝난 것으로 본다. 뒤늦게 꺼지면 알린다.
            self.forget(sent);
        }
        // 답 없는 해제를 상자 없이 끝냈는데 연결이 남아 있다. 이 앱의 해제로 두면 뒤에 다른 곳에서 꺼진 것을
        // 알리지 못한다. 꺼짐이나 해제하는 중을 본 때에는 이 앱의 해제가 된 것이라 둔다.
        if !tell
            && refused == Refused::Unknown
            && sent == Sent::Disconnect
            && matches!(&self.observed, Some(Observed::Active(_)))
        {
            self.memory.told.own_release = false;
        }
        let lost = match refused {
            Refused::Unknown => Some(Lost::Unanswered),
            Refused::Unreachable => Some(Lost::Unsent),
            _ => None,
        };
        if tell {
            self.memory.told.reconnect_refused = sent == Sent::Connect
                && self.reconnecting
                && !self.memory.starting
                && matches!(
                    &self.observed,
                    Some(Observed::Off | Observed::NoConfig { .. })
                );
            self.memory.told.failure_untold = !untidy;
            self.memory.failure = Some(Failure {
                kind,
                detail: match refused {
                    Refused::Failed(detail)
                    | Refused::NotHeld(detail)
                    | Refused::NotConfirmed(detail)
                    | Refused::Disabled(detail)
                    | Refused::Stale(detail)
                    | Refused::NoConfig(detail) => detail,
                    // 서비스의 문장이 없다.
                    Refused::Busy | Refused::Unreachable | Refused::Unknown => String::new(),
                },
                lost,
            });
        }
    }

    /// 바빠서 거부된 연결인데 "해제하는 중" 화면이 말해 주지 못한다(C2-R6). 메인 화면이 보이지 않으면
    /// 누른 사람은 연결되는 줄 안다. 보이고 있으면 그 화면이 스스로 말한다.
    fn busy_unseen(&self, sent: Sent, refused: &Refused) -> bool {
        sent == Sent::Connect
            && *refused == Refused::Busy
            && !self.foreground
            && self.observed == Some(Observed::Pending)
    }

    /// 되지 않은 명령을 이 앱이 시작한 일로 남기지 않는다(뒤에 다른 곳에서 된 것은 알려야 한다).
    /// "서비스 시작"의 실패는 해제의 기억에 닿지 않는다.
    fn forget(&mut self, sent: Sent) {
        if sent == Sent::Disconnect {
            self.memory.told.own_release = false;
            self.memory.leaving = None;
        }
        // 예약은 무엇을 누르든 그때 버려진다(act). "서비스 시작" 뒤에는 남아 있지 않다.
        self.then_connect = None;
    }

    fn fail(&mut self, kind: FailureKind) {
        self.memory.told.failure_untold = true;
        self.memory.failure = Some(Failure {
            kind,
            detail: String::new(),
            lost: None,
        });
    }

    fn seen(&mut self, asked: Asked) {
        let now = now();
        let Asked {
            status,
            exits,
            health,
        } = asked;
        match &exits {
            Some(Ok(Exits::List {
                exits,
                connect_timeout_seconds,
            })) => {
                self.memory.exits = exits.clone();
                self.memory.connect_timeout_seconds = Some(*connect_timeout_seconds);
            }
            // 읽지 못한 설정의 옛 출구로 연결 칸을 그리지 않는다.
            Some(Ok(Exits::Missing | Exits::Unreadable(_))) => self.memory.exits.clear(),
            Some(Err(_)) | None => {}
        }
        self.memory.starting = status == Ok(Reply::Starting);
        self.memory.starting_since = match self.memory.starting_since {
            // 잠깐 닿지 않은 것으로 세던 것을 버리지 않는다.
            since if status.is_err() => since,
            _ if !self.memory.starting => None,
            since => since.or(Some(now)),
        };
        let unreachable = |memory: &mut Memory| {
            Observed::Unreachable(
                health.map_or(Reach::Checking, |health| memory.reach(health, now)),
            )
        };
        // 막혀 있는데 서비스가 출구를 모른다. 설정이 없거나 깨져 있어도 막혀 있다고 알리고 해제할 수 있게 한다.
        let blocked = |memory: &mut Memory, vpn| {
            let config = match &exits {
                Some(Ok(Exits::Missing)) => Config::Missing,
                Some(Ok(Exits::Unreadable(_))) => Config::Unreadable,
                Some(Ok(Exits::List { exits, .. })) if exits.is_empty() => Config::Unreadable,
                Some(Ok(Exits::List { .. })) => Config::Listed,
                Some(Err(_)) | None => return unreachable(memory),
            };
            Observed::OffBlocked(config, vpn)
        };
        let next = match status {
            Err(_) => unreachable(&mut self.memory),
            Ok(Reply::Pending) => Observed::Pending,
            // 차단이 걸렸는지 서비스가 아직 확인하지 못했다. 보던 화면을 그대로 두고(누른 버튼은 진행 표시),
            // 본 것이 없으면 확인 중으로 둔다. "연결하는 중"은 차단이 걸렸다는 뜻이라 앞질러 그리지 않는다.
            Ok(Reply::Starting) => match &self.observed {
                Some(seen @ (Observed::Off | Observed::OffBlocked(..))) => seen.clone(),
                // 차단됨에서 누른 다시 연결. 연결됨 같은 다른 상태를 보던 중이면 그 화면을 남기지 않는다.
                Some(Observed::Active(seen)) if seen.state == ActiveState::Blocked => {
                    Observed::Active(seen.clone())
                }
                _ => Observed::Unreachable(Reach::Checking),
            },
            // 연결됐거나 막힌 동안에는 설정이 깨져도 그 상태의 화면을 그대로 둔다.
            Ok(Reply::Active(active)) => Observed::Active(active),
            Ok(Reply::BlockedUnknown {
                killswitch_active: false,
            }) => Observed::Exposed,
            Ok(Reply::BlockedUnknown { .. }) => blocked(&mut self.memory, Vpn::Unknown),
            Ok(Reply::Unstated(sentence)) => Observed::Unstated(sentence),
            // 네 조합 가운데 연결 프로세스가 없는 둘은 있던 화면이다(명세 15.15절).
            Ok(Reply::Unconfigured {
                unreadable,
                killswitch_active,
                connection_process,
            }) => {
                self.memory.exits.clear();
                self.memory.config_error =
                    unreadable.clone().filter(|sentence| !sentence.is_empty());
                match (killswitch_active, connection_process) {
                    (_, true) => Observed::Unconfigured {
                        unreadable,
                        killswitch_active,
                    },
                    (true, false) => Observed::OffBlocked(
                        if unreadable.is_some() {
                            Config::Unreadable
                        } else {
                            Config::Missing
                        },
                        Vpn::Off,
                    ),
                    (false, false) => Observed::NoConfig { unreadable },
                }
            }
            Ok(Reply::Off {
                killswitch_active: true,
            }) => blocked(&mut self.memory, Vpn::Off),
            Ok(Reply::Off { .. }) => match &exits {
                Some(Ok(Exits::Missing)) => Observed::NoConfig { unreadable: None },
                Some(Ok(Exits::Unreadable(sentence))) => Observed::NoConfig {
                    unreadable: Some(sentence.clone()),
                },
                Some(Ok(Exits::List { exits, .. })) if exits.is_empty() => Observed::NoConfig {
                    unreadable: Some(String::new()),
                },
                Some(Ok(Exits::List { .. })) => Observed::Off,
                Some(Err(_)) | None => unreachable(&mut self.memory),
            },
        };
        // 다른 곳(작업 관리자의 시작 프로그램, 제거)에서 바뀐 것도 따라간다. 바뀌었으면 실패 줄은 옛말이다.
        let autostart = registry::autostart();
        if autostart != self.memory.autostart {
            self.memory.autostart_failed = None;
        }
        self.memory.autostart = autostart;
        self.memory.guide = guide_file().is_some();
        self.memory.observe(self.observed.as_ref(), &next, now);
        // 한참 뒤에 본 꺼짐에 연결을 보내지 않는다. 사용자가 잊은 뒤의 자동 연결이 된다.
        let late = now.saturating_sub(self.then_connect_since) > view::late_seconds(&self.memory);
        let idle = !self.commanding && !self.releasing;
        let (fire, dropped) = match next {
            // 해제의 답을 받은 뒤에 보낸다. 명령 둘이 함께 나가지 않게 한다.
            // 출구를 모르는 채 누른 "해제 후 다시 연결"은 해제까지만 된다(명세 15.13절).
            Observed::Off if idle && !late => match self.then_connect.take() {
                Some(exit) if exit.is_empty() => (None, true),
                fire => (fire, false),
            },
            Observed::Off | Observed::Active(_) | Observed::Pending => {
                (None, late && self.then_connect.take().is_some())
            }
            Observed::Unreachable(_)
            | Observed::NoConfig { .. }
            | Observed::OffBlocked(..)
            | Observed::Unstated(_)
            | Observed::Unconfigured { .. } => (None, self.then_connect.take().is_some()),
            Observed::Exposed => (None, late && self.then_connect.take().is_some()),
        };
        self.observed = Some(next);
        if let Some(exit) = fire {
            self.connect(exit);
            self.reconnecting = true;
        }
        if dropped {
            // 예약한 연결을 조용히 버리지 않는다. 뒤늦게 다시 보내지도 않는다.
            self.fail(FailureKind::Reconnect);
        }
    }

    fn guide_opened(&mut self, opened: bool) {
        self.memory.guide_failed = !opened;
    }

    fn act(&mut self, name: &str, argument: Option<String>) {
        // 서비스와 무관하다. 명령의 답을 기다리는 중에도 되고, 실패 상자와 예약한 연결을 건드리지 않는다.
        if name == "toggleAutostart" {
            let wanted = !registry::autostart();
            let changed = registry::set_autostart(wanted);
            self.memory.autostart_failed = (!changed).then_some(wanted);
            self.memory.autostart = registry::autostart();
            return;
        }
        // 설명서를 열지 못한 줄은 서비스에 관한 다음 조작이나 다시 누를 때 사라진다.
        self.memory.guide_failed = false;
        if name == "openGuide" {
            let messages = self.messages.clone();
            std::thread::spawn(move || {
                let opened = guide_file().is_some_and(|path| open_file(&path));
                let _ = messages.send(Message::Guide(opened));
            });
            return;
        }
        // 명령의 답을 기다리는 동안 누른 것은 버린다. 해제만은 연결의 답을 기다리는 중에도 보낸다
        // (어떤 대기도 막힌 사람이 차단을 풀 길을 닫지 않는다. 명세 15.4절).
        if self.releasing || (self.commanding && name != "disconnect") {
            let releasing = matches!(&self.memory.busy, Some(busy) if busy.release);
            if matches!(name, "disconnect" | "reconnect") && !releasing {
                self.fail(FailureKind::Busy);
            }
            return;
        }
        // 실패 상자는 다음 조작에 사라진다.
        self.memory.failure = None;
        self.then_connect = None;
        match name {
            // 출구를 모르는 채 보호되지 않는 화면의 "해제 후 다시 연결"은 해제까지만 한다. 빈 출구가 그 표시다
            // (서비스는 이름이 빈 출구가 든 설정을 받지 않으므로 진짜 출구와 겹치지 않는다).
            "reconnect" if self.observed == Some(Observed::Exposed) => {
                self.disconnect();
                self.then_connect = Some(String::new());
                self.then_connect_since = now();
            }
            // 그 밖의 출구 없는 연결은 화면 쪽의 잘못이다. 조용히 버리지 않고, 해제도 보내지 않는다.
            "connect" | "reconnect" if argument.is_none() => self.fail(FailureKind::ConnectNoExit),
            "connect" => self.connect(argument.unwrap_or_default()),
            "disconnect" => self.disconnect(),
            "reconnect" => {
                self.disconnect();
                if self.releasing {
                    self.then_connect = argument;
                    self.then_connect_since = now();
                }
            }
            "start" => {
                self.memory
                    .pressed("start", None, self.observed.as_ref(), now());
                self.send(Sent::Start, service::start);
            }
            "dismissNote" => self.memory.firewall_note = false,
            // recheck와 화면 안의 조작(touch)은 다시 조회만 한다.
            _ => self.ask(false),
        }
    }

    fn send(&mut self, sent: Sent, run: impl FnOnce() -> Result<(), Refused> + Send + 'static) {
        self.memory.accepted = None;
        let on = self.observed.as_ref().map(view::key).unwrap_or_default();
        let blocked = self.observed.as_ref().is_some_and(memory::blocked_state);
        match sent {
            Sent::Disconnect => {
                self.releasing = true;
                let waited_start =
                    matches!(&self.memory.leaving, Some(leaving) if leaving.waited_start);
                self.release_pressed = Pressed {
                    on,
                    blocked,
                    waited_start,
                };
            }
            Sent::Connect | Sent::Start => {
                self.commanding = true;
                self.command_pressed = Pressed {
                    on,
                    blocked,
                    waited_start: false,
                };
            }
        }
        // 새로 보낸 연결·해제는 미뤄 둔 판정을 버린다. "서비스 시작"은 버리지 않는다(명세 15.12절).
        if sent != Sent::Start {
            self.deferred.clear();
        }
        // 시험은 명령을 보내지 않는다. 결과를 done에 직접 넣는다.
        if cfg!(test) {
            return;
        }
        let messages = self.messages.clone();
        std::thread::spawn(move || {
            let _ = messages.send(Message::Done(sent, run()));
        });
    }

    fn connect(&mut self, exit: String) {
        self.memory
            .pressed("connect", Some(exit.clone()), self.observed.as_ref(), now());
        self.connect_exit.clone_from(&exit);
        self.reconnecting = false;
        self.send(Sent::Connect, move || service::connect(&exit));
    }

    fn disconnect(&mut self) {
        let (current, seen) = match &self.observed {
            // 서비스가 연결을 막 받은 동안에는 그 연결을 해제한다(명세 15.4절). 화면은 꺼짐을 보고 있을 수 있다.
            Some(current) if self.memory.starting => (current, Some(ActiveState::Connecting)),
            Some(current @ Observed::Active(active)) => (current, Some(active.state)),
            // 서비스가 상태를 주지 못했다. 본 상태가 없으면 BLOCKED를 싣는다(서비스 규격).
            Some(
                current @ (Observed::Exposed
                | Observed::Unstated(_)
                | Observed::Unconfigured { .. }
                | Observed::OffBlocked(Config::Missing | Config::Unreadable, _)),
            ) => (current, Some(ActiveState::Blocked)),
            Some(current @ Observed::OffBlocked(_, Vpn::Off)) => (current, None),
            Some(current @ Observed::OffBlocked(_, Vpn::Unknown)) => {
                (current, Some(ActiveState::Blocked))
            }
            _ => return,
        };
        self.memory.pressed_disconnect(current, now());
        self.release_is_cancel = matches!(&self.memory.leaving, Some(leaving) if leaving.cancel);
        // 연결을 시작하는 중에 누른 취소는 그 시작이 끝난 뒤에야 해제가 시작된다. 화면이 "끝나지 않음"으로
        // 넘어간 뒤에도 얼마간 답을 기다린다.
        let wait = Duration::from_secs(
            view::late_seconds(&self.memory).saturating_add(RELEASE_ANSWER_MARGIN_SECONDS),
        );
        self.send(Sent::Disconnect, move || service::disconnect(seen, wait));
    }
}

#[tauri::command]
fn current(shared: State<Shared>) -> View {
    shared.latest.lock().unwrap().clone()
}

#[tauri::command]
fn act(app: AppHandle, shared: State<Shared>, name: String, argument: Option<String>) {
    // 화면에서 온 조작의 이름과 시각만 남긴다(손 검증에서 누름이 있었는지 가른다). 인자는 적지 않는다.
    // 알림 기록(shell::notify)과 같은 자리에 두고 같은 때에 지운다.
    #[cfg(debug_assertions)]
    if name.bytes().all(|byte| byte.is_ascii_alphabetic()) {
        use std::io::Write;
        let log = std::env::temp_dir().join("homevpn-acts.log");
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log)
        {
            let _ = writeln!(file, "{}\t{name}", now());
        }
    }
    // 끝내기는 앱만 끝낸다. VPN과 차단은 서비스가 쥐고 있어 달라지지 않는다.
    if name == "quit" {
        app.exit(0);
        return;
    }
    let _ = shared.messages.send(Message::Act { name, argument });
}

/// 화면이 메인인지 알린다. 알림을 낼지 정할 때 쓴다.
#[tauri::command]
fn screen(shell: State<shell::Shell>, main: bool) {
    shell
        .main_screen
        .store(main, std::sync::atomic::Ordering::Relaxed);
}

fn main() {
    // 제거 프로그램이 부른다. 이 앱이 사용자 레지스트리에 쓴 것(시작 시 실행, 알림의 앱 이름)을 지우고 끝난다.
    if std::env::args().any(|argument| argument == "--forget") {
        registry::forget(shell::APP_ID);
        return;
    }
    registry::register_app_id(shell::APP_ID, shell::APP_NAME);
    // WebView2는 이 변수로 디버그 포트를 연다. 변수가 든 환경에서 앱이 뜨면 이 PC의 다른 계정도 붙어 버튼을 누를 수 있다.
    // 그 길만 막는다. 이 사용자의 권한으로 도는 프로그램은 어차피 파이프에 직접 명령을 보낼 수 있다.
    // WebView2가 만들어지기 전, 스레드를 띄우기 전에 지운다.
    #[cfg(not(debug_assertions))]
    std::env::remove_var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS");
    let (messages, received) = channel();
    // 첫 답을 받기 전의 모습.
    let waiting = view::view(
        &Observed::Unreachable(Reach::Checking),
        &Memory::default(),
        now(),
    );
    let latest = Arc::new(Mutex::new(waiting));
    tauri::Builder::default()
        // 다시 실행하면 첫 프로세스가 창을 앞으로 가져온다. 다른 플러그인보다 먼저 등록한다.
        .plugin(tauri_plugin_single_instance::init(
            |app, _arguments, _folder| shell::show(app),
        ))
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                shell::closed(window.app_handle());
            }
        })
        .manage(Shared {
            messages: messages.clone(),
            latest: latest.clone(),
        })
        .invoke_handler(tauri::generate_handler![current, act, screen])
        .setup(move |app| {
            shell::setup(app.app_handle(), &latest.lock().unwrap().tray)?;
            // "Windows 시작 시 실행"으로 뜬 때에는 창 없이 트레이에만 있는다.
            if !std::env::args().any(|argument| argument == "--hidden") {
                shell::show(app.app_handle());
            }
            // 진짜 서비스에 붙은 줄 착각하지 않게 창에 드러낸다.
            #[cfg(all(not(feature = "fake"), feature = "dev-pipe"))]
            if let (Some(name), Some(window)) =
                (service::dev_pipe(), app.get_webview_window("main"))
            {
                let _ = window.set_title(&format!("HomeVPN [개발] {name}"));
            }
            // 서비스의 첫 답이 늦어도 설정의 스위치는 맞게 보인다(Worker::new가 읽는다).
            let worker = Worker::new(messages, latest);
            let handle = app.app_handle().clone();
            std::thread::spawn(move || worker.run(handle, received));
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("HomeVPN 화면을 시작하지 못함");
}

#[cfg(test)]
mod tests {
    use super::*;
    use service::Active;

    fn active(state: ActiveState) -> Observed {
        Observed::Active(Active {
            exit: "home".into(),
            state,
            path: None,
            killswitch_active: true,
            awaiting_recovery: false,
            last_checked_unix: None,
            error: None,
            relay_bytes: None,
        })
    }

    /// 닿았는지를 화면에서 읽는 여느 경우.
    fn told(
        observed: Option<&Observed>,
        sent: Sent,
        refused: &Refused,
        pressed: bool,
        starting: bool,
        connect_exit: &str,
    ) -> bool {
        let reached = !matches!(observed, None | Some(Observed::Unreachable(_)));
        tells(
            observed,
            reached,
            sent,
            refused,
            pressed,
            starting,
            connect_exit,
        )
    }

    #[test]
    fn 답_없는_명령의_증거는_그_사이_누른_서비스_시작에_덮이지_않는다() {
        // 연결됨에서 해제 → 서비스 멈춤 → 답 없음 → "서비스 시작" → 다시 연결됨. 명령과 함께 온 상태만 본다.
        let connected = active(ActiveState::Connected);
        let pressed_on = view::key(&connected);
        let pressed = unchanged(Some(&connected), &pressed_on);
        assert!(told(
            Some(&connected),
            Sent::Disconnect,
            &Refused::Unknown,
            pressed,
            false,
            ""
        ));
        // 꺼짐에서 누른 연결도 같다. 상태가 달라졌으면 알리지 않는다.
        let off_key = view::key(&Observed::Off);
        assert!(told(
            Some(&Observed::Off),
            Sent::Connect,
            &Refused::Unknown,
            unchanged(Some(&Observed::Off), &off_key),
            false,
            "home"
        ));
        assert!(!unchanged(Some(&connected), &off_key));
    }

    #[test]
    fn 본_것_없이_시작하는_중에_못_나간_취소는_바로_알린다() {
        // 화면은 "상태를 확인하는 중"이지만 서비스는 답하고 있다. 미루지 않는다.
        let unseen = Observed::Unreachable(Reach::Checking);
        let unsent = Refused::Unreachable;
        assert!(tells(
            Some(&unseen),
            true,
            Sent::Disconnect,
            &unsent,
            true,
            true,
            ""
        ));
        assert!(!tells(
            Some(&unseen),
            false,
            Sent::Disconnect,
            &unsent,
            true,
            true,
            ""
        ));
    }

    #[test]
    fn 실패는_알리는_것이_기본이다() {
        let failed = Refused::Failed("거부".into());
        let tells_failed =
            |observed: &Observed, sent| told(Some(observed), sent, &failed, true, false, "home");
        // 풀 버튼이 있는 화면은 모두 해제의 실패를 알린다. 새 화면이 생기면 여기에 더한다.
        for observed in [
            active(ActiveState::Connected),
            active(ActiveState::Blocked),
            Observed::OffBlocked(Config::Listed, Vpn::Off),
            Observed::Unstated(String::new()),
            Observed::Exposed,
            Observed::Unconfigured {
                unreadable: None,
                killswitch_active: true,
            },
            Observed::Unconfigured {
                unreadable: None,
                killswitch_active: false,
            },
        ] {
            assert!(tells_failed(&observed, Sent::Disconnect), "{observed:?}");
        }
        assert!(tells_failed(&Observed::Off, Sent::Connect));
        assert!(tells_failed(&active(ActiveState::Blocked), Sent::Connect));

        // 알리지 않는 경우.
        let checking = Observed::Unreachable(Reach::Checking);
        assert!(!tells_failed(&Observed::Off, Sent::Disconnect));
        assert!(!tells_failed(&Observed::Pending, Sent::Disconnect));
        assert!(!tells_failed(&checking, Sent::Disconnect));
        assert!(!tells_failed(&checking, Sent::Connect));
        assert!(!tells_failed(
            &active(ActiveState::Connected),
            Sent::Connect
        ));
        assert!(told(
            Some(&active(ActiveState::Connected)),
            Sent::Connect,
            &failed,
            true,
            false,
            "seoul"
        ));
        assert!(tells_failed(&checking, Sent::Start));
        assert!(!tells_failed(&Observed::Off, Sent::Start));
        assert!(!told(None, Sent::Connect, &failed, true, false, "home"));

        // 답을 받지 못한 명령은 상태가 누른 때와 같을 때만.
        let connected = active(ActiveState::Connected);
        let unknown = |pressed, starting| {
            told(
                Some(&connected),
                Sent::Disconnect,
                &Refused::Unknown,
                pressed,
                starting,
                "",
            )
        };
        assert!(unknown(true, false));
        assert!(!unknown(false, false));
        assert!(!unknown(true, true));
        // 연결을 시작하는 중에 못 나간 취소는 알린다.
        assert!(told(
            Some(&Observed::Off),
            Sent::Disconnect,
            &failed,
            true,
            true,
            ""
        ));
        assert!(!told(
            Some(&Observed::Off),
            Sent::Disconnect,
            &Refused::Unknown,
            true,
            false,
            ""
        ));
        assert!(told(
            Some(&connected),
            Sent::Disconnect,
            &Refused::Unreachable,
            true,
            false,
            ""
        ));
    }
}

#[cfg(test)]
mod flow;
