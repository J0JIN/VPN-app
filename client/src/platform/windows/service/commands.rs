//! 요청을 처리한다. 연결, 해제, 조회는 지금의 CLI를 자식 프로세스로 돌린다. 연결 프로세스는 서비스가 멈춰도 남는다.
//! 개인키는 여기서 읽지 않는다. 자식인 connect만 읽는다.

use super::requests::{self, ConnectPlan, Failure, Kind, Observed, Request};
use crate::config::Config;
use crate::net;
use crate::plan::State;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs::File;
use std::io::Read;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    ERROR_INVALID_PARAMETER, FILETIME, STILL_ACTIVE, WAIT_OBJECT_0,
};
use windows_sys::Win32::Storage::FileSystem::{
    GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
};
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, TerminateProcess,
    WaitForSingleObject, CREATE_NO_WINDOW, DETACHED_PROCESS, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};

/// 조회가 이보다 오래 걸리면 끝낸다(wireguard.dll 호출에는 시간 제한이 없다).
const STATUS_TIMEOUT: Duration = Duration::from_secs(10);
/// 이보다 새 결과는 다시 쓴다. 여러 화면이 물어도 조회 프로세스가 늘지 않는다.
const STATUS_FRESH: Duration = Duration::from_millis(500);
/// connect 요청은 이 안에 답한다. 그 뒤에도 연결 프로세스가 상태를 쓰지 않았으면 조회가 시작하는 중으로 알린다.
const START_LIMIT: Duration = Duration::from_secs(10);
/// 상태를 쓰지 않은 연결 프로세스를 이만큼 지나면 멈춘 것으로 보고, 파일에 남은 상태를 그대로 답한다. 그래야 다시 연결이 그 프로세스를 끝낼 수 있다.
/// connect 요청은 START_LIMIT에 마지막 조회(STATUS_TIMEOUT)를 더한 때까지 답하지 않을 수 있다. 그보다 길어야 요청이 답한 뒤에도 앞 연결의 상태가 보이지 않는다. 해제는 그 프로세스를 끝내지 못하고
/// 제한 시간(기본 15초) + 15초 뒤 실패하므로, 취소가 실패로 끝날 무렵에는 다시 연결할 수 있다.
const FIRST_STATE_LIMIT: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(100);
/// 드라이버를 쥐는 프로세스를 연결이 기다려 주는 시간.
const KEEP_TIMEOUT: Duration = Duration::from_secs(5);
/// 새로 띄운 쥐는 프로세스가 이름을 차지할 때까지 해제가 기다리는 시간.
const HOLDER_START: Duration = Duration::from_secs(1);
/// 해제가 끝난 뒤 연결 프로세스가 사라지기를 기다리는 시간. 소유권 이름이 먼저 사라진다.
const EXIT_GRACE: Duration = Duration::from_secs(2);

type Report = Result<(Observed, Value), Failure>;

#[derive(Default)]
pub struct Commands {
    /// 연결과 해제는 한 번에 하나만 한다.
    changing: Mutex<()>,
    /// 상태를 읽을 수 없는 동안 하고 있는 일. 이때 조회에는 상태 대신 이것을 답한다.
    pending: Mutex<Option<Value>>,
    /// 마지막 조회와 끝난 때. 조회하는 동안 잠가 겹치지 않게 한다.
    last: Mutex<Option<(Instant, Report)>>,
    /// 집 터널이 응답하지 않는 것을 처음 본 때.
    unresponsive: Mutex<Option<requests::Unresponsive>>,
    /// 이 서비스가 마지막으로 띄운 연결 프로세스와 출구. 기록 파일을 쓰지 못했을 때도 살아 있는지 안다.
    connection: Mutex<Option<(String, Child)>>,
    /// 그 연결을 띄우기 바로 앞의 때와 상태 파일. 아직 그 파일이면 연결이 상태를 쓰지 않은 것이다. 없었거나 읽지 못했으면 None.
    before_start: Mutex<Option<(Instant, StateFile)>>,
    /// 마지막으로 믿고 읽은 설정의 state_dir. 설정이 사라진 뒤 해제할 때 상태 파일을 지우는 데 쓴다.
    state_dir: Mutex<Option<PathBuf>>,
}

/// 상태 파일의 볼륨과 파일 번호. 저장은 새 파일로 바꿔 넣는 것이라 글이 같아도 번호가 바뀐다.
type StateFile = (u32, u64);

fn state_file(config: &Config) -> std::io::Result<StateFile> {
    let file = File::open(crate::state_path(config))?;
    let mut found = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut found) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let index = u64::from(found.nFileIndexHigh) << 32 | u64::from(found.nFileIndexLow);
    Ok((found.dwVolumeSerialNumber, index))
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

struct Pending<'a>(&'a Mutex<Option<Value>>);

impl<'a> Pending<'a> {
    fn set(slot: &'a Mutex<Option<Value>>, value: Value) -> Self {
        *lock(slot) = Some(value);
        Pending(slot)
    }
}

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        *lock(self.0) = None;
    }
}

/// 설정을 읽지 못하면 상태를 알 수 없다. 막혀 있는지와 연결 프로세스가 있는지는 설정 없이도 알 수 있어 함께 준다.
/// 막혀 있는지도 확인하지 못하면 설정보다 그것을 먼저 알린다.
fn failed(failure: &Failure, killswitch: impl FnOnce() -> Result<bool, String>) -> Value {
    let mut response = json!({"error": failure.error, "kind": failure.kind});
    if matches!(failure.kind, Some(Kind::NoConfig | Kind::BadConfig)) {
        match killswitch() {
            Ok(active) => response["killswitch_active"] = active.into(),
            Err(error) => return json!({"error": error, "kind": null}),
        }
        response["connection_process"] = (!net::holder_missing()).into();
    }
    response
}

/// 명령줄의 글에 나오는 명령과 앱 사용자에게 할 말. 낱말로 바꾸면 파일 이름과 Windows의 오류까지 바뀌므로 문구로 찾는다.
const APP_WORDS: [(&str, &str); 10] = [
    (
        "homevpn disconnect 뒤 다시 연결할 것",
        "해제한 뒤 다시 연결할 것",
    ),
    ("disconnect하면 풀림", "해제하면 풀림"),
    ("disconnect하면 정리됨", "해제하면 정리됨"),
    ("다시 connect하거나 disconnect", "다시 연결하거나 해제할 것"),
    (
        "계속되면 disconnect 뒤 다시 connect",
        "계속되면 해제한 뒤 다시 연결할 것",
    ),
    (
        "homevpn status로 확인하고, 끊으려면 homevpn disconnect",
        "잠시 뒤 상태를 다시 보고, 끊으려면 해제할 것",
    ),
    (
        "출구를 바꾸려면 먼저 homevpn disconnect",
        "출구를 바꾸려면 먼저 해제할 것",
    ),
    (
        "터널을 유지하는 connect 프로세스",
        "터널을 유지하는 연결 프로세스",
    ),
    ("잠시 뒤 다시 homevpn disconnect", "잠시 뒤 다시 해제할 것"),
    (
        "scripts/fetch-wireguard-nt.ps1로 받아 실행 파일 옆에 둘 것",
        "HomeVPN을 다시 설치할 것",
    ),
];

fn use_app_words(response: &mut Value) {
    for place in ["/error", "/status/error"] {
        if let Some(Value::String(text)) = response.pointer_mut(place) {
            *text = for_app(text);
        }
    }
}

fn for_app(text: &str) -> String {
    APP_WORDS
        .iter()
        .fold(text.to_string(), |text, (command, words)| {
            text.replace(command, words)
        })
}

/// 차단이 없는 CONNECTING은 화면에 차단이 사라진 것으로 보인다. 아직 걸지 않은 것은 pending으로 구분해 준다.
fn status_answer(observed: &Observed, status: Value) -> Value {
    if observed.starting && !observed.killswitch_active {
        let pending = json!({"command": "connect", "exit": observed.exit});
        return json!({"pending": pending, "status": null});
    }
    json!({"pending": null, "status": status})
}

impl Commands {
    pub fn answer(&self, line: &[u8]) -> String {
        let mut response = self
            .handle(line)
            .unwrap_or_else(|failure| failed(&failure, net::killswitch_leftover));
        response["ok"] = response.get("error").is_none().into();
        use_app_words(&mut response);
        response.to_string()
    }

    fn handle(&self, line: &[u8]) -> Result<Value, Failure> {
        match requests::parse(line)? {
            Request::Status {} => self.status(),
            Request::Exits {} => exits(),
            Request::Connect { exit } => self.connect(&exit),
            Request::Disconnect { seen } => self.disconnect(seen),
        }
    }

    fn status(&self) -> Result<Value, Failure> {
        let pending = || lock(&self.pending).clone();
        if let Some(pending) = pending() {
            return Ok(json!({"pending": pending, "status": null}));
        }
        load_config()?;
        let report = self.query();
        // 조회하는 동안 시작한 연결이나 해제의 중간 상태는 알리지 않는다.
        if let Some(pending) = report.as_ref().err().cloned().or_else(pending) {
            return Ok(json!({"pending": pending, "status": null}));
        }
        let (observed, status) = report.expect("하고 있는 일이 있으면 위에서 답함")?;
        Ok(status_answer(&observed, status))
    }

    /// 기다리는 사이 받아들여진 일이 있으면 조회하지 않고 그것을 Err로 준다.
    fn query(&self) -> Result<Report, Value> {
        let asked = Instant::now();
        let mut last = lock(&self.last);
        if let Some(pending) = lock(&self.pending).clone() {
            return Err(pending);
        }
        if let Some((finished, report)) = last.as_ref() {
            if *finished >= asked || finished.elapsed() < STATUS_FRESH {
                return Ok(report.clone());
            }
        }
        let report = self.observe();
        *last = Some((Instant::now(), report.clone()));
        Ok(report)
    }

    /// 조회하고, 아직 시작하지 못한 연결 프로세스가 있는지와 응답 없는 집 연결이 스스로 복구하기를 기다리는 중인지를 더한다.
    fn observe(&self) -> Report {
        self.observe_with(&load_config()?, net::holder_missing, run_status)
    }

    fn observe_with(
        &self,
        config: &Config,
        holder_missing: impl Fn() -> bool,
        query: impl FnOnce() -> Report,
    ) -> Report {
        *lock(&self.state_dir) = Some(config.state_dir.clone());
        // 조회보다 먼저 본다. 나중에 보면 그 사이 끝난 연결을 시작하는 중으로, 막 소유권을 얻은 연결을 앞 연결의 상태로 알린다.
        let without_holder = holder_missing();
        let unwritten_for = self.state_unwritten_for(config);
        let (mut observed, mut status) = query()?;
        // 앞 상태가 남은 다시 연결에는 차단이 있는 것이 보통이다. 없으면 시작하는 중으로 가리지 않고 보호되지 않는다고 알린다.
        let starting = unwritten_for.is_some_and(|passed| passed < FIRST_STATE_LIMIT);
        let unwritten = without_holder || (starting && observed.killswitch_active);
        if let Some(exit) = self.running_connection(config) {
            if requests::mark_starting(&mut observed, &exit, unwritten) {
                status["state"] = json!(observed.state);
                status["exit"] = json!(observed.exit);
                status["error"] = Value::Null;
            }
        }
        // 아직 상태를 쓰지 않은 연결은 파일에 CONNECTED가 남아 있어도 연결된 적이 없어 스스로 복구하지 않는다.
        let unresponsive = observed.state == State::Blocked
            && unwritten_for.is_none()
            && recovers_by_itself(config, holder_missing);
        let waiting = requests::awaiting_recovery(
            &mut lock(&self.unresponsive),
            unresponsive,
            Instant::now(),
        );
        observed.awaiting_recovery = waiting;
        status["awaiting_recovery"] = waiting.into();
        Ok((observed, status))
    }

    fn remember_state_file(&self, config: &Config) {
        *lock(&self.before_start) = state_file(config).ok().map(|file| (Instant::now(), file));
    }

    /// 띄운 연결이 아직 상태를 쓰지 않았으면 띄운 뒤 지난 시간. 파일이 없거나 확인하지 못하면 쓴 것으로 본다.
    /// 파일이 없으면 상태가 꺼짐으로 읽혀 어차피 시작하는 중으로 답한다.
    fn state_unwritten_for(&self, config: &Config) -> Option<Duration> {
        let (started, before) = (*lock(&self.before_start))?;
        let unchanged = state_file(config).is_ok_and(|now| now == before);
        unchanged.then(|| started.elapsed())
    }

    /// 서비스가 띄운 연결 프로세스가 살아 있으면 그 출구. 서비스가 다시 시작했으면 기록에서 찾는다.
    fn running_connection(&self, config: &Config) -> Option<String> {
        if let Some((exit, child)) = lock(&self.connection).as_mut() {
            if !gone(child) {
                return Some(exit.clone());
            }
        }
        recorded_connection(config)
            .filter(|(_, process)| !exiting(process.as_raw_handle()))
            .map(|(started, _)| started.exit)
    }

    /// 해제한 뒤에도 연결 프로세스가 살아 있으면 다시 연결할 수 있으므로 해제했다고 답하지 않는다.
    fn check_connection_ended(&self) -> Result<(), String> {
        let deadline = Instant::now() + EXIT_GRACE;
        while let Some((_, child)) = lock(&self.connection).as_mut() {
            if gone(child) {
                break;
            }
            if Instant::now() >= deadline {
                return Err(
                    "차단은 풀었지만 시작하던 연결 프로세스가 남아 있어 다시 연결될 수 있음. 사라지지 않으면 Windows를 다시 시작할 것".into(),
                );
            }
            std::thread::sleep(POLL);
        }
        Ok(())
    }

    /// 앞의 결과를 쓰지 않고 새로 조회한다.
    fn refresh(&self) -> Report {
        let mut last = lock(&self.last);
        let report = self.observe();
        *last = Some((Instant::now(), report.clone()));
        report
    }

    fn connect(&self, exit: &str) -> Result<Value, Failure> {
        let _changing = self
            .changing
            .try_lock()
            .map_err(|_| Failure::new(Kind::Busy, "다른 연결이나 해제를 처리하는 중"))?;
        let config = load_config()?;
        if !config.exits.contains_key(exit) && !config.homes.contains_key(exit) {
            return Err("설정에 없는 출구".to_string().into());
        }
        // 거부할 요청이 연결 중으로 보이지 않게, 조회를 막은 채 정하고 받아들인 것만 알린다.
        let (plan, _pending) = {
            let mut last = lock(&self.last);
            // 거부하면 기다리던 조회가 이 결과를 쓴다. 다시 조회하면 답이 두 배로 늦어진다.
            let report = self.observe();
            *last = Some((Instant::now(), report.clone()));
            let (observed, _) = report?;
            let plan = requests::plan_connect(&observed, exit, !net::holder_missing())?;
            *last = None;
            let connecting = json!({"command": "connect", "exit": exit});
            (plan, Pending::set(&self.pending, connecting))
        };
        // 응답 없는 연결을 끝내는 것도 드라이버를 내리므로 그보다 먼저 쥔다.
        keep_driver_loaded(&config);
        // 조회가 연결 프로세스의 이름을 잠깐 열어 두면 새 connect가 이미 있는 것으로 보고 거부한다.
        // 여기서부터는 pending이 있어 새 조회 프로세스가 뜨지 않는다.
        if let ConnectPlan::Replace = plan {
            replace_connection(
                net::killswitch_present,
                net::restore_home_killswitch,
                net::tunnel_holds_driver_alone,
                || stop_unresponsive(&config),
            )?;
        }
        // 위의 조회와 끝내기에 시간이 걸린다. 그 사이 폴더가 바뀌었을 수 있다.
        let config = load_config()?;
        self.remember_state_file(&config);
        let (mut child, recorded) = start(&config, exit)?;
        let settled = match recorded {
            Ok(()) => self.wait_until_settled(&config, &mut child),
            Err(error) => Err(stop_unrecorded(
                &child,
                &error,
                net::tunnel_holds_driver_alone(),
            )),
        };
        // 끝내지 못한 것도 남긴다. 해제가 이 핸들로 살아 있는지 본다.
        *lock(&self.connection) = Some((exit.to_string(), child));
        // 위의 기다림이 끝난 뒤 연결이 시작되기 전에 끝났을 수 있다.
        replace_missing_driver_holder();
        settled?;
        Ok(json!({}))
    }

    fn wait_until_settled(&self, config: &Config, child: &mut Child) -> Result<(), String> {
        let started = Instant::now();
        let mut unprotected_since = None;
        while started.elapsed() < START_LIMIT {
            if let Some(status) = child
                .try_wait()
                .map_err(|error| format!("연결 프로세스 확인 실패: {error}"))?
            {
                *lock(&self.last) = None;
                // 0은 그 사이 해제됨, 1은 BLOCKED로 끝남(상태에 남는다). 그 밖은 시작하지 못한 것이다.
                return match status.code() {
                    Some(0 | 1) => Ok(()),
                    _ => Err(last_line(&log_path(config, "connect"))),
                };
            }
            if let Ok((observed, _)) = self.refresh() {
                // 상태를 쓰기 전에는 차단이 없는 것이 당연하므로 쓴 뒤부터 센다.
                let waited = if observed.killswitch_active
                    || observed.starting
                    || observed.state == State::Disconnected
                {
                    unprotected_since = None;
                    Duration::ZERO
                } else {
                    unprotected_since.get_or_insert_with(Instant::now).elapsed()
                };
                if requests::settled(&observed, waited) {
                    return Ok(());
                }
            }
            std::thread::sleep(POLL);
        }
        Ok(())
    }

    fn disconnect(&self, seen: State) -> Result<Value, Failure> {
        // 시작하는 연결은 기다렸다가 해제한다. 해제가 이미 돌고 있으면 기다릴 것이 없다.
        let disconnecting = |pending: &Value| pending["command"] == "disconnect";
        if lock(&self.pending).as_ref().is_some_and(disconnecting) {
            return Err(Failure::new(Kind::Busy, "이미 해제하는 중"));
        }
        let _changing = lock(&self.changing);
        let _pending = Pending::set(&self.pending, json!({"command": "disconnect"}));
        let mut last = lock(&self.last);
        *last = None;
        // 조회가 실패하면 화면이 본 상태와 맞는지 알 수 없다. 그래도 해제는 한다.
        let observed = self.observe().ok();
        let observed = observed.as_ref().map(|(observed, _)| observed);
        let seen_checked = requests::check_disconnect(observed, seen)?;
        // 누가 끝냈으면 연결 프로세스가 어댑터를 지우지 못하고 기다린다. 명령줄로 띄운 연결은 쥐는 프로세스가 없으면
        // 바로 지우므로, 새 프로세스가 드라이버를 올리는 때와 겹치지 않게 이름을 차지할 때까지 본다.
        if replace_missing_driver_holder() {
            let deadline = Instant::now() + HOLDER_START;
            while net::driver_holder() == Ok(None) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        // 설정이 없거나 깨지거나 믿을 수 없어도 막힌 사람이 풀 수 있어야 한다.
        let Ok(config) = load_config() else {
            let state_dir = lock(&self.state_dir).clone();
            run(&release_arguments(state_dir.as_deref())).map_err(disconnect_failure)?;
            self.check_connection_ended()?;
            return Ok(json!({"seen_checked": seen_checked}));
        };
        let log = log_path(&config, "disconnect");
        let Ok(mut child) = homevpn(&["disconnect"], &log) else {
            // 다른 프로그램이 기록 파일을 열어 두어도 풀 수 있어야 한다.
            run(&["disconnect"]).map_err(disconnect_failure)?;
            self.check_connection_ended()?;
            return Ok(json!({"seen_checked": seen_checked}));
        };
        let status = child
            .wait()
            .map_err(|error| format!("해제 프로세스 확인 실패: {error}"))?;
        if !status.success() {
            return Err(disconnect_failure(last_line(&log)));
        }
        self.check_connection_ended()?;
        Ok(json!({"seen_checked": seen_checked}))
    }
}

/// 서비스가 다시 떴는데 연결이 남아 있으면 해제하기 전에 쥔다. 연결이 없으면 첫 연결 때 쥔다.
pub fn keep_running_connection() {
    if net::holder_missing() {
        return;
    }
    if let Ok(config) = load_config() {
        keep_driver_loaded(&config);
    }
}

/// 연결이 떠 있는데 드라이버를 쥐는 프로세스가 사라졌으면 다시 띄운다. 띄웠으면 true. 쥐기를 기다리지는 않는다.
fn replace_missing_driver_holder() -> bool {
    if net::driver_holder() != Ok(None) || net::holder_missing() {
        return false;
    }
    let Err(error) = spawn_driver_holder() else {
        return true;
    };
    if let Ok(config) = load_config() {
        note_holder_failure(&log_path(&config, "service"), &error);
    }
    false
}

fn note_holder_failure(log: &Path, error: &str) {
    let _ = std::fs::write(log, format!("드라이버를 쥐는 프로세스: {error}\n"));
}

/// 쥐지 못해도 연결은 계속한다. 기록은 마지막 실패 하나만 남고, 쥐면 지운다.
fn keep_driver_loaded(config: &Config) {
    let log = log_path(config, "service");
    // 설치한 뒤 첫 연결이면 상태 폴더가 아직 없다.
    let _ = std::fs::create_dir_all(&config.state_dir);
    match wait_for_driver_holder(net::driver_holder, spawn_driver_holder) {
        Ok(()) => drop(std::fs::remove_file(log)),
        Err(error) => note_holder_failure(&log, &error),
    }
}

/// 없으면 띄우고, 쥘 때까지 기다린다. 늦어도 끝내지 않는다. 만들던 어댑터가 사라지며 드라이버가 내려갈 수 있다.
fn wait_for_driver_holder(
    mut holder: impl FnMut() -> Result<Option<bool>, String>,
    mut spawn: impl FnMut() -> Result<Child, String>,
) -> Result<(), String> {
    let deadline = Instant::now() + KEEP_TIMEOUT;
    let mut child: Option<Child> = None;
    loop {
        match holder()? {
            Some(true) => return Ok(()),
            // 쥐지 못한 채 쉬던 프로세스가 기다리는 사이 끝날 수 있다.
            None if child.is_none() => child = Some(spawn()?),
            _ => {}
        }
        if let Some(ended) = &mut child {
            let status = ended
                .try_wait()
                .map_err(|error| format!("확인 실패: {error}"))?;
            if let Some(status) = status {
                if !status.success() {
                    let mut reason = String::new();
                    if let Some(output) = &mut ended.stderr {
                        let _ = output.read_to_string(&mut reason);
                    }
                    return Err(format!("{status}. {}", reason.trim()));
                }
                // 다른 스레드가 띄운 프로세스가 먼저 차지했다. 그것을 기다린다.
                child = None;
            }
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "{}초 안에 쥐지 못함(앞 어댑터가 사라지기를 기다리는 중일 수 있음)",
                KEEP_TIMEOUT.as_secs()
            ));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Windows가 끝날 때까지 남으므로 파일이나 폴더를 붙들지 않게 한다. 기록 파일 대신 파이프를 넘기고, 현재 폴더는 드라이브의 맨 위로 둔다.
/// 콘솔이 있으면 로그아웃 신호를 받아 끝날 수 있어 콘솔 없이 띄운다.
fn spawn_driver_holder() -> Result<Child, String> {
    let mut command = command(&["hold-driver"])?;
    let root = Path::new(command.get_program()).ancestors().last();
    let root = root.map(Path::to_path_buf).unwrap_or_default();
    command
        .current_dir(root)
        .creation_flags(DETACHED_PROCESS)
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("실행 실패: {error}"))
}

fn load_config() -> Result<Config, Failure> {
    let bad = |error| Failure::new(Kind::BadConfig, error);
    let path = crate::config_path();
    let file = Path::new(&path);
    // 파일이 있는지도 폴더를 확인한 뒤에 본다. 폴더가 링크면 다른 곳에 있는 파일의 유무를 알려 주게 된다.
    if file
        .parent()
        .is_some_and(|directory| std::fs::symlink_metadata(directory).is_ok())
    {
        super::check_files().map_err(bad)?;
    }
    if !file.exists() {
        let error = format!("설정 파일 {path} 없음");
        return Err(Failure::new(Kind::NoConfig, error));
    }
    crate::load_config().map_err(bad)
}

/// 설정을 읽지 않고 연결과 차단을 푼다. 소유권은 프로세스가 끝나야 놓이므로 서비스 안에서 하지 않는다.
/// 상태 파일의 위치를 알면(state_dir) 함께 넘겨 지우게 한다. 두면 설정을 되돌렸을 때 보호되지 않는 것으로 보인다.
fn release_arguments(state_dir: Option<&Path>) -> Vec<&str> {
    let state_dir = state_dir.and_then(Path::to_str);
    ["service", "release"]
        .into_iter()
        .chain(state_dir)
        .collect()
}

fn run(arguments: &[&str]) -> Result<(), String> {
    let output = command(arguments)?
        .output()
        .map_err(|error| format!("해제 프로세스 실행 실패: {error}"))?;
    if !output.status.success() {
        return Err(reason(&output.stderr));
    }
    Ok(())
}

/// BLOCKED로 보고된 연결이 스스로 복구를 시작할 수 있는지. 집 출구가 연결된 채 응답만 없을 때다(상태 파일은 CONNECTED).
/// 클라우드 출구에는 복구가 없고, 검증이나 복구에 실패해 끝난 연결은 상태 파일도 BLOCKED다.
fn recovers_by_itself(config: &Config, holder_missing: impl Fn() -> bool) -> bool {
    // 상태 파일이 깨졌으면 스스로 복구할 연결로 보지 않는다. 조회는 그 이유를 이미 알린다.
    let saved = crate::load_saved(config).unwrap_or(None);
    saved.is_some_and(|saved| {
        matches!(saved.state, State::Connected | State::Recovering)
            && config.homes.contains_key(&saved.exit)
    }) && !holder_missing()
}

/// 이름과 종류, 연결 제한 시간만 준다. 주소와 키는 넘기지 않는다.
fn exits() -> Result<Value, Failure> {
    let config = load_config()?;
    let list = |names: Vec<&String>, kind: &str| -> Vec<Value> {
        names
            .into_iter()
            .map(|name| json!({"name": name, "kind": kind}))
            .collect()
    };
    let mut exits = list(config.homes.keys().collect(), "home");
    exits.extend(list(config.exits.keys().collect(), "cloud"));
    Ok(json!({"exits": exits, "connect_timeout_seconds": config.connect_timeout_seconds}))
}

fn command(arguments: &[&str]) -> Result<Command, String> {
    let program =
        std::env::current_exe().map_err(|error| format!("실행 파일 경로 확인 실패: {error}"))?;
    let mut command = Command::new(program);
    command
        .args(arguments)
        .env(net::STARTED_BY_SERVICE, "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);
    Ok(command)
}

/// 출력은 파이프가 아니라 파일로 보낸다. 서비스가 멈춰도 연결 프로세스가 쓰기 오류로 죽지 않는다.
/// 상태 폴더는 관리자만 읽는다. 기록에는 공인 주소가 들어간다.
fn homevpn(arguments: &[&str], log: &Path) -> Result<Child, String> {
    let failed = |error| format!("{} 만들기 실패: {error}", log.display());
    if let Some(directory) = log.parent() {
        std::fs::create_dir_all(directory).map_err(failed)?;
    }
    command(arguments)?
        .stderr(File::create(log).map_err(failed)?)
        .spawn()
        .map_err(|error| format!("homevpn 실행 실패: {error}"))
}

fn log_path(config: &Config, name: &str) -> PathBuf {
    config.state_dir.join(format!("{name}.log"))
}

fn last_line(log: &Path) -> String {
    let text = std::fs::read(log).unwrap_or_default();
    reason(&text)
}

/// 해제는 다른 프로세스가 하므로 마지막 줄로만 까닭을 안다. 같은 상수를 쓰는 문장이라 통째로 비교한다.
fn disconnect_failure(error: String) -> Failure {
    let kind = match error.as_str() {
        net::DRIVER_NOT_HELD => Some(Kind::DriverNotHeld),
        net::BLOCK_NOT_CONFIRMED => Some(Kind::BlockNotConfirmed),
        _ => None,
    };
    Failure { kind, error }
}

fn reason(output: &[u8]) -> String {
    let text = String::from_utf8_lossy(output);
    let line = text.lines().rev().find(|line| !line.trim().is_empty());
    line.map_or("homevpn이 이유 없이 끝남", |line| {
        line.strip_prefix("homevpn: ").unwrap_or(line)
    })
    .to_string()
}

fn run_status() -> Report {
    let mut child = command(&["status", "--json"])?
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("상태 조회 실행 실패: {error}"))?;
    let deadline = Instant::now() + STATUS_TIMEOUT;
    while child
        .try_wait()
        .map_err(|error| format!("상태 조회 확인 실패: {error}"))?
        .is_none()
    {
        if Instant::now() >= deadline {
            let _ = child.kill();
            return Err("상태 조회 시간 초과".to_string().into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let output = child
        .wait_with_output()
        .map_err(|error| format!("상태 조회 읽기 실패: {error}"))?;
    if !output.status.success() {
        return Err(reason(&output.stderr).into());
    }
    let failed = |error| format!("상태 해석 실패: {error}");
    let status: Value = serde_json::from_slice(&output.stdout).map_err(failed)?;
    let observed = Observed::deserialize(&status).map_err(failed)?;
    Ok((observed, status))
}

/// 서비스가 띄운 연결 프로세스. 서비스가 다시 시작한 뒤에도 그 프로세스 하나만 가리킨다(번호는 다시 쓰이므로 만든 때도 본다).
#[derive(Serialize, Deserialize)]
struct Started {
    pid: u32,
    created: u64,
    /// 이 항목을 쓰지 않던 판의 기록에는 없다.
    #[serde(default)]
    exit: String,
}

fn started_path(config: &Config) -> PathBuf {
    config.state_dir.join("service-connect.json")
}

/// 띄운 프로세스와 기록한 결과.
fn start(config: &Config, exit: &str) -> Result<(Child, Result<(), String>), String> {
    let child = homevpn(&["connect", exit], &log_path(config, "connect"))?;
    let recorded = created(child.as_raw_handle()).and_then(|created| {
        let started = Started {
            pid: child.id(),
            created,
            exit: exit.into(),
        };
        let text = serde_json::to_string(&started).expect("기록은 항상 JSON으로 바뀜");
        crate::write_durable(config, &started_path(config), &text)
    });
    Ok((child, recorded))
}

/// 기록하지 못한 연결은 명령줄의 해제나 다시 시작한 서비스가 찾지 못해 해제한 뒤에 연결될 수 있다. 끝내고 실패의 이유를 돌려준다.
/// 상태를 차단보다 먼저 쓰므로 그 사이 차단이 걸렸으면 막힌 것으로 보이고 해제로 풀린다.
/// 그 프로세스의 터널만 드라이버를 쥐고 있으면(unsafe_to_end) 끝내지 않는다. 드라이버가 내려가 Windows가 멈출 수 있다.
fn stop_unrecorded(child: &Child, error: &str, unsafe_to_end: bool) -> String {
    let ended = if unsafe_to_end {
        Err("WireGuard 드라이버를 안전하게 내리지 못함".into())
    } else {
        end(child.id(), child.as_raw_handle(), EXIT_GRACE)
    };
    match ended {
        Ok(_) => format!(
            "연결을 기록하지 못해 중단함. 인터넷이 막혀 있으면 앱에서 해제할 것: {error}"
        ),
        Err(refused) => format!(
            "연결을 기록하지 못했고({error}) 띄운 프로세스도 끝내지 못해 연결될 수 있음. 앱에서 해제할 것: {refused}"
        ),
    }
}

fn created(process: RawHandle) -> Result<u64, String> {
    let mut times = [FILETIME::default(); 4];
    let [creation, exit, kernel, user] = &mut times;
    if unsafe { GetProcessTimes(process, creation, exit, kernel, user) } == 0 {
        return Err(format!(
            "프로세스 시각 확인 실패: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(u64::from(creation.dwHighDateTime) << 32 | u64::from(creation.dwLowDateTime))
}

fn image(process: RawHandle) -> Option<PathBuf> {
    let mut buffer = [0u16; 1024];
    let mut length = buffer.len() as u32;
    let read =
        unsafe { QueryFullProcessImageNameW(process, 0, buffer.as_mut_ptr(), &mut length) } != 0;
    read.then(|| String::from_utf16_lossy(&buffer[..length as usize]).into())
}

/// 기록이 가리키는 프로세스가 아직 그 프로세스이고 끝나지 않았을 때만 연다. 끝낼 권한은 따로 연다.
/// 한꺼번에 열면 권한이 없는 것을 프로세스가 없는 것으로 보게 된다.
fn open_started(started: &Started, program: &Path) -> Option<OwnedHandle> {
    let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
    let process = unsafe { OpenProcess(access, 0, started.pid) };
    if process.is_null() {
        return None;
    }
    let process = unsafe { OwnedHandle::from_raw_handle(process) };
    // 끝난 프로세스도 누가 핸들을 쥐고 있으면 열린다.
    let running = unsafe { WaitForSingleObject(process.as_raw_handle(), 0) } != WAIT_OBJECT_0;
    let same = created(process.as_raw_handle()) == Ok(started.created)
        && image(process.as_raw_handle())
            .is_some_and(|image| image.as_os_str().eq_ignore_ascii_case(program.as_os_str()));
    (running && same).then_some(process)
}

/// 서비스가 띄운 연결 프로세스가 살아 있으면 그 기록과 핸들.
fn recorded_connection(config: &Config) -> Option<(Started, OwnedHandle)> {
    let program = std::env::current_exe().ok()?;
    let text = std::fs::read_to_string(started_path(config)).ok()?;
    let started = serde_json::from_str::<Started>(&text).ok()?;
    let process = open_started(&started, &program)?;
    Some((started, process))
}

/// 서비스가 띄운 연결 프로세스가 살아 있는지. 없는 것과 확인하지 못한 것을 가른다.
/// 업데이트가 실행 파일의 이름을 바꾼 뒤에도 묻기 때문에 `open_started`와 달리 경로를 보지 않는다.
pub fn recorded_running(config: &Config) -> Result<bool, String> {
    let path = started_path(config);
    let unknown = |error: String| format!("연결 기록 {} 확인 실패: {error}", path.display());
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(unknown(error.to_string())),
    };
    let started: Started =
        serde_json::from_str(&text).map_err(|error| unknown(error.to_string()))?;
    // 그 번호를 다시 쓴 Windows의 프로세스는 관리자에게도 조회만 허락할 수 있다. 기다릴 권한까지 청하면 확인하지 못한다.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, started.pid) };
    if process.is_null() {
        let error = std::io::Error::last_os_error();
        // 그 번호의 프로세스가 없다.
        if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
            return Ok(false);
        }
        return Err(unknown(error.to_string()));
    }
    let process = unsafe { OwnedHandle::from_raw_handle(process) };
    let same = created(process.as_raw_handle()).map_err(unknown)? == started.created;
    // 끝나는 중이어도 없는 것으로 본다. 소유권을 얻기 전이었으면 차단을 걸 수 없고, 얻었으면 더 실행되지 않을 때까지 holder_present가 본다.
    Ok(same && !exiting(process.as_raw_handle()))
}

/// 해제한 뒤 남은 연결 기록을 지운다. 깨졌거나 그 번호를 열 수 없는 기록을 두면 등록을 지운 뒤에도 check가 끝내 답하지 못한다.
/// 기록한 연결이 아직 돌면 남긴다. 막 시작한 연결은 차단도 소유권도 없어 check가 이 기록으로만 볼 수 있다.
/// 깨진 기록으로는 도는 연결을 찾을 수 없다. 그 연결은 앞의 해제가 끝냈고, 기록하지 못한 연결은 서비스가 바로 끝낸다.
pub fn forget_record(
    config: &Config,
    trusted: impl FnOnce(&Path, &[PathBuf]) -> Result<(), String>,
) -> Result<(), String> {
    let path = started_path(config);
    if recorded_running(config) == Ok(true) {
        return Err("기록한 연결이 아직 끝나지 않음".into());
    }
    trusted(&config.state_dir, std::slice::from_ref(&path))?;
    match std::fs::remove_file(&path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("{} 삭제 실패: {error}", path.display()))
        }
        _ => Ok(()),
    }
}

/// process는 부르는 쪽이 쥔, pid의 핸들이다. 쥐고 있는 동안에는 그 번호가 다른 프로세스에 다시 쓰이지 않는다.
/// 끝내기를 받아들였거나 이미 끝나는 중이지만 limit 안에 사라지지 않으면 false.
fn end(pid: u32, process: RawHandle, limit: Duration) -> Result<bool, String> {
    let accepted = terminate(pid);
    let milliseconds = limit.as_millis() as u32;
    let gone = unsafe { WaitForSingleObject(process, milliseconds) } == WAIT_OBJECT_0;
    end_result(gone, exiting(process), accepted)
}

/// 끝나는 중이어도, 보안 제품이 막아도 같은 "액세스 거부"다. 종료 코드가 정해졌는지로 가른다.
fn end_result(gone: bool, exiting: bool, accepted: Result<(), String>) -> Result<bool, String> {
    if gone || exiting {
        return Ok(gone);
    }
    accepted.map(|()| false)
}

/// 끝났거나 끝나는 중이라 더 실행되지 않는다. 확인하지 못하면 살아 있는 것으로 본다.
fn gone(child: &mut Child) -> bool {
    matches!(child.try_wait(), Ok(Some(_))) || exiting(child.as_raw_handle())
}

/// 종료 코드가 정해졌으면 끝났거나 끝나는 중이라 더 실행되지 않는다. 읽지 못하면 살아 있는 것으로 본다.
fn exiting(process: RawHandle) -> bool {
    let mut code = 0;
    let read = unsafe { GetExitCodeProcess(process, &mut code) } != 0;
    read && code != STILL_ACTIVE as u32
}

fn terminate(pid: u32) -> Result<(), String> {
    let failed = |step| format!("{step}: {}", std::io::Error::last_os_error());
    let process = unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) };
    if process.is_null() {
        return Err(failed("끝낼 권한 얻기 실패"));
    }
    let process = unsafe { OwnedHandle::from_raw_handle(process) };
    if unsafe { TerminateProcess(process.as_raw_handle(), 1) } == 0 {
        return Err(failed("끝내기 실패"));
    }
    Ok(())
}

/// 소유권을 얻지 못한 채 남은 연결 프로세스를 끝낸다. 두면 해제한 뒤에 연결한다.
/// 부르는 쪽이 소유권을 쥔 채 불러야 한다. 그래야 그 프로세스가 차단이나 어댑터를 만들기 전이다.
pub fn stop_starting(config: &Config) -> Result<(), String> {
    let Some((started, process)) = recorded_connection(config) else {
        return Ok(());
    };
    let ended = end(started.pid, process.as_raw_handle(), Duration::from_secs(5)).map_err(|error| {
        format!("시작하던 연결 프로세스를 끝내지 못함(차단은 바꾸지 않음). HomeVPN 서비스가 실행 중일 때 앱에서 연결을 취소하고, 되풀이되면 Windows를 다시 시작한 뒤 해제할 것: {error}")
    })?;
    if !ended {
        // 끝내기를 받아들인 프로세스는 더 실행되지 않아 다시 연결하지 못한다. 막힌 채 두지 않고 계속 푼다.
        crate::log("시작하던 연결 프로세스가 끝나는 중인 채로 남음. 해제는 계속함");
    }
    Ok(())
}

/// 앞 연결을 끝내면 터널도 함께 사라진다. 차단이 없으면 그 순간부터 평문이 나가고, 그 터널만 드라이버를 쥐고 있으면(alone)
/// Windows가 멈출 수 있다. 차단 확인은 오래 걸릴 수 있어 쥔 것은 그 뒤, 끝내기 바로 앞에서 본다.
/// 다시 걸면 앞 연결의 터널 허용도 지워지므로, 그 뒤에 거부하면 앞 연결은 막힌 채 남는다. 다시 연결하거나 해제하면 풀린다.
fn replace_connection(
    blocked: impl Fn() -> bool,
    restore: impl FnOnce() -> Result<(), String>,
    alone: impl FnOnce() -> bool,
    stop: impl FnOnce() -> Result<(), String>,
) -> Result<(), Failure> {
    net::when_blocked(blocked, restore, || {
        if alone() {
            return Err(Failure::new(Kind::DriverNotHeld, "WireGuard 드라이버를 안전하게 내리지 못해 다시 연결하지 않음. 차단은 유지됨. 다시 연결해 보고, 그래도 안 되면 PC를 다시 시작한 뒤 연결할 것"));
        }
        Ok(stop()?)
    })
    .map_err(|cause| {
        Failure::new(
            Kind::BlockNotConfirmed,
            format!("차단을 확인하지 못해 앞 연결을 끝내지 않음. 앞 연결 프로세스는 그대로임. {cause}"),
        )
    })?
}

/// 응답 없는 연결 프로세스를 끝낸다. 터널과 바깥 허용은 그 프로세스와 함께 사라지고 영구 차단표는 남는다.
fn stop_unresponsive(config: &Config) -> Result<(), String> {
    let Some((started, process)) = recorded_connection(config) else {
        // 그 사이 스스로 끝났으면 끝낼 것이 없다.
        if net::holder_missing() {
            return Ok(());
        }
        return Err(
            "응답 없는 연결을 이 서비스가 띄우지 않아 끝내지 않음. 먼저 해제해야 함".into(),
        );
    };
    let ended = end(
        started.pid,
        process.as_raw_handle(),
        Duration::from_secs(10),
    )
    .map_err(|error| format!("응답 없는 연결 프로세스를 끝내지 못함(차단은 유지): {error}"))?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while ended && Instant::now() < deadline {
        if net::holder_missing() {
            return Ok(());
        }
        std::thread::sleep(POLL);
    }
    Err("응답 없는 연결 프로세스가 끝나지 않음(차단은 유지)".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::Saved;
    use windows_sys::Win32::Security::{SetKernelObjectSecurity, DACL_SECURITY_INFORMATION};

    #[test]
    fn reason_is_the_last_line_without_the_prefix() {
        assert_eq!(
            reason("homevpn: 차단표 적용\nhomevpn: 설정에 없는 출구: x\n\n".as_bytes()),
            "설정에 없는 출구: x"
        );
        assert_eq!(reason(b""), "homevpn이 이유 없이 끝남");
    }

    /// 명령줄의 글을 고쳐 표와 어긋나면 앱에 명령이 그대로 나온다.
    #[test]
    fn answers_do_not_tell_app_users_to_type_commands() {
        let sources = [
            include_str!("../../../main.rs"),
            include_str!("../../../home.rs"),
            include_str!("../../../plan.rs"),
            include_str!("../mod.rs"),
            include_str!("../tunnel.rs"),
        ];
        let mut texts = Vec::new();
        for (command, _) in APP_WORDS {
            let before = texts.len();
            // 줄마다 첫 따옴표 안의 글만 본다.
            let lines = sources.iter().flat_map(|source| source.lines());
            let written = lines.filter_map(|line| line.split('"').nth(1));
            texts.extend(written.filter(|text| text.contains(command)));
            assert!(texts.len() > before, "명령줄의 글에 없음: {command}");
        }
        // 문구 셋은 두 곳에 있다. 한쪽만 고쳐도 알아챈다.
        assert_eq!(texts.len(), APP_WORDS.len() + 3, "{texts:#?}");
        for text in texts {
            let shown = for_app(text);
            for command in ["homevpn ", "connect", "scripts"] {
                assert!(!shown.contains(command), "{shown}");
            }
        }
        // 명령이 아닌 것은 그대로 둔다.
        let other = "service-connect.json 쓰기 실패: connection refused";
        assert_eq!(for_app(other), other);
        let mut answer =
            json!({"error": "disconnect하면 풀림", "status": {"error": "disconnect하면 풀림"}});
        use_app_words(&mut answer);
        assert_eq!(answer["error"], "해제하면 풀림");
        assert_eq!(answer["status"]["error"], "해제하면 풀림");
    }

    #[test]
    fn a_tunnel_that_was_kept_has_its_own_kind() {
        for (error, kind) in [
            (net::DRIVER_NOT_HELD, "driver_not_held"),
            (net::BLOCK_NOT_CONFIRMED, "block_not_confirmed"),
        ] {
            let printed = format!("homevpn: 차단표 적용\nhomevpn: {error}\n");
            let failure = disconnect_failure(reason(printed.as_bytes()));
            let answer = failed(&failure, || unreachable!("차단은 상태 조회가 알린다"));
            assert_eq!(answer["kind"], kind);
        }
        assert_eq!(disconnect_failure("다른 까닭".into()).kind, None);
    }

    /// (처음 차단이 있는지, 다시 걸기가 되는지, 쥐지 못했는지) -> 한 일의 차례와 kind
    #[test]
    fn an_unresponsive_connection_is_ended_only_when_blocked_and_held() {
        for (present, restorable, alone, expected, kind) in [
            (true, true, false, &["쥔 것 확인", "끝냄"][..], None),
            (
                false,
                true,
                false,
                &["다시 걺", "쥔 것 확인", "끝냄"][..],
                None,
            ),
            (
                true,
                true,
                true,
                &["쥔 것 확인"][..],
                Some(Kind::DriverNotHeld),
            ),
            (
                false,
                false,
                true,
                &["다시 걺"][..],
                Some(Kind::BlockNotConfirmed),
            ),
        ] {
            let blocked = std::cell::Cell::new(present);
            let done = std::cell::RefCell::new(Vec::new());
            let result = replace_connection(
                || blocked.get(),
                || {
                    done.borrow_mut().push("다시 걺");
                    blocked.set(restorable);
                    restorable.then_some(()).ok_or("실패".into())
                },
                || {
                    done.borrow_mut().push("쥔 것 확인");
                    alone
                },
                || {
                    done.borrow_mut().push("끝냄");
                    Ok(())
                },
            );
            assert_eq!(done.into_inner(), expected);
            assert_eq!(result.err().and_then(|failure| failure.kind), kind);
        }
    }

    #[test]
    fn processes_know_that_the_service_started_them() {
        let command = command(&["connect"]).unwrap();
        assert!(command
            .get_envs()
            .any(|(name, value)| name == net::STARTED_BY_SERVICE && value.is_some()));
    }

    fn long_process() -> Child {
        Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap()
    }

    /// 쥐지 못한 채 있던 프로세스가 기다리는 사이 끝나면 한 번만 새로 띄운다.
    #[test]
    fn starts_a_new_holder_when_the_waiting_one_ends() {
        let mut seen = vec![Some(true), None, None, Some(false), Some(false)];
        let mut spawned = Vec::new();
        let waited = wait_for_driver_holder(
            || Ok(seen.pop().unwrap()),
            || {
                let child = long_process();
                spawned.push(child.id());
                Ok(child)
            },
        );
        for pid in &spawned {
            terminate(*pid).unwrap();
        }
        assert_eq!(waited, Ok(()));
        assert_eq!(spawned.len(), 1);
    }

    #[test]
    fn a_recorded_connection_is_running_ended_or_unknown() {
        let (config, _) = crate::tests::state_fixture("recorded-running");
        let write = |text: &str| {
            std::fs::create_dir_all(&config.state_dir).unwrap();
            std::fs::write(started_path(&config), text).unwrap();
        };
        assert_eq!(recorded_running(&config), Ok(false));
        let mut child = long_process();
        let pid = child.id();
        let time = created(child.as_raw_handle()).unwrap();
        write(&json!({"pid": pid, "created": time}).to_string());
        assert_eq!(recorded_running(&config), Ok(true));
        // 번호만 같은 다른 프로세스.
        write(&json!({"pid": pid, "created": time + 1}).to_string());
        assert_eq!(recorded_running(&config), Ok(false));
        write("{");
        assert!(recorded_running(&config).is_err());
        write(&json!({"pid": pid, "created": time}).to_string());
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(recorded_running(&config), Ok(false));
        // 핸들까지 닫으면 그 번호의 프로세스가 없어진다.
        drop(child);
        assert_eq!(recorded_running(&config), Ok(false));
        std::fs::remove_dir_all(&config.state_dir).unwrap();
    }

    #[test]
    fn a_process_that_only_allows_queries_is_still_told_apart() {
        let (config, _) = crate::tests::state_fixture("recorded-query-only");
        std::fs::create_dir_all(&config.state_dir).unwrap();
        let mut child = long_process();
        let time = created(child.as_raw_handle()).unwrap();
        let query_only = net::security_attributes("D:(A;;0x1000;;;WD)").unwrap();
        let limited = unsafe {
            SetKernelObjectSecurity(
                child.as_raw_handle(),
                DACL_SECURITY_INFORMATION,
                query_only.lpSecurityDescriptor,
            )
        };
        assert_ne!(limited, 0);
        for (recorded, running) in [(time, true), (time + 1, false)] {
            let text = json!({"pid": child.id(), "created": recorded}).to_string();
            std::fs::write(started_path(&config), text).unwrap();
            assert_eq!(recorded_running(&config), Ok(running));
        }
        child.kill().unwrap();
        child.wait().unwrap();
        std::fs::remove_dir_all(&config.state_dir).unwrap();
    }

    #[test]
    fn a_leftover_record_is_forgotten_unless_its_connection_runs() {
        let (config, _) = crate::tests::state_fixture("forget-record");
        let path = started_path(&config);
        let write = |text: &str| {
            std::fs::create_dir_all(&config.state_dir).unwrap();
            std::fs::write(&path, text).unwrap();
        };
        let anywhere = |_: &Path, _: &[PathBuf]| Ok(());
        assert_eq!(forget_record(&config, anywhere), Ok(()));

        write("{");
        assert!(recorded_running(&config).is_err());
        // 임시 폴더는 일반 사용자가 바꿀 수 있다.
        assert!(forget_record(&config, super::super::check_state_dir).is_err());
        assert!(path.exists());
        assert_eq!(forget_record(&config, anywhere), Ok(()));
        assert_eq!(recorded_running(&config), Ok(false));

        let mut child = long_process();
        let time = created(child.as_raw_handle()).unwrap();
        write(&json!({"pid": child.id(), "created": time}).to_string());
        assert!(forget_record(&config, anywhere).is_err());
        assert_eq!(recorded_running(&config), Ok(true));
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(forget_record(&config, anywhere), Ok(()));
        assert!(!path.exists());
        std::fs::remove_dir_all(&config.state_dir).unwrap();
    }

    #[test]
    fn opens_only_the_recorded_process() {
        let mut child = long_process();
        let program = image(child.as_raw_handle()).unwrap();
        let mut started = Started {
            pid: child.id(),
            created: created(child.as_raw_handle()).unwrap(),
            exit: "home".into(),
        };
        assert!(open_started(&started, &program).is_some());
        assert!(open_started(&started, Path::new(r"C:\other\homevpn.exe")).is_none());
        started.created += 1;
        assert!(open_started(&started, &program).is_none());
        started.created -= 1;
        let process = open_started(&started, &program).unwrap();
        assert!(!exiting(process.as_raw_handle()));
        assert_eq!(
            end(started.pid, process.as_raw_handle(), Duration::from_secs(5)),
            Ok(true)
        );
        // 대조한 뒤 끝난 프로세스는 끝내기를 거부해도 실패가 아니다.
        assert!(terminate(started.pid).is_err());
        assert!(exiting(process.as_raw_handle()));
        assert_eq!(
            end(started.pid, process.as_raw_handle(), Duration::from_secs(5)),
            Ok(true)
        );
        // child가 핸들을 쥐고 있어 번호로는 아직 열린다. 끝난 것은 살아 있는 것으로 보지 않는다.
        assert!(open_started(&started, &program).is_none());
        assert_eq!(child.wait().unwrap().code(), Some(1));
    }

    #[test]
    fn only_a_live_process_that_refuses_to_end_is_an_error() {
        let refused = || Err("거부".to_string());
        assert_eq!(end_result(true, true, refused()), Ok(true));
        assert_eq!(end_result(false, true, refused()), Ok(false));
        assert_eq!(end_result(false, true, Ok(())), Ok(false));
        assert_eq!(end_result(false, false, Ok(())), Ok(false));
        assert_eq!(
            end_result(false, false, refused()),
            refused().map(|()| false)
        );
    }

    #[test]
    fn an_unrecorded_connection_is_ended() {
        let mut child = Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        let answer = stop_unrecorded(&child, "디스크 가득 참", true);
        assert!(answer.contains("끝내지 못해 연결될 수 있음"));
        assert_eq!(child.try_wait().unwrap(), None);
        let answer = stop_unrecorded(&child, "디스크 가득 참", false);
        assert_eq!(
            answer,
            "연결을 기록하지 못해 중단함. 인터넷이 막혀 있으면 앱에서 해제할 것: 디스크 가득 참"
        );
        assert_eq!(child.wait().unwrap().code(), Some(1));
    }

    #[test]
    fn a_connection_left_after_the_release_is_an_error() {
        let commands = Commands::default();
        assert!(commands.check_connection_ended().is_ok());
        let child = Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        *lock(&commands.connection) = Some(("home".into(), child));
        assert!(commands.check_connection_ended().is_err());
        if let Some((_, child)) = lock(&commands.connection).as_mut() {
            child.kill().unwrap();
        }
        assert!(commands.check_connection_ended().is_ok());
    }

    #[test]
    fn a_starting_connection_is_pending_until_it_is_blocked() {
        let status = json!({"state": "CONNECTING", "exit": "home", "killswitch_active": false});
        let mut observed = Observed::deserialize(&status).unwrap();
        assert_eq!(status_answer(&observed, status.clone())["status"], status);
        observed.starting = true;
        assert_eq!(
            status_answer(&observed, status.clone()),
            json!({"pending": {"command": "connect", "exit": "home"}, "status": null})
        );
        observed.killswitch_active = true;
        assert_eq!(status_answer(&observed, status.clone())["status"], status);
    }

    /// 연결 프로세스 하나가 소유권을 쥐고 살아 있는 서비스. 조회는 상태 파일을 읽어 막힌 채로 답한다.
    struct Running {
        commands: Commands,
        config: Config,
        saved: Saved,
        blocked: bool,
        responding: bool,
    }

    impl Running {
        fn new(name: &str) -> Self {
            let (mut config, saved) = crate::tests::state_fixture(name);
            let homes = crate::config::tests::with_home("");
            config.homes = crate::config::parse(&homes).unwrap().homes;
            let commands = Commands::default();
            *lock(&commands.connection) = Some(("home".into(), long_process()));
            Running {
                commands,
                config,
                saved,
                blocked: true,
                responding: true,
            }
        }

        /// 연결을 띄운 지 ago만큼 지난 것으로 한다.
        fn launched(&self, ago: Duration) {
            let mut before = lock(&self.commands.before_start);
            before.as_mut().unwrap().0 = Instant::now().checked_sub(ago).unwrap();
        }

        fn plan(&self) -> Result<ConnectPlan, Failure> {
            requests::plan_connect(&self.observe(|| ()).0, "home", true)
        }

        fn store(&mut self, state: State) {
            self.saved.state = state;
            crate::store(&self.config, &self.saved).unwrap();
        }

        /// meanwhile은 상태를 읽은 뒤, 조회가 끝나기 전에 일어나는 일이다.
        fn observe(&self, meanwhile: impl FnOnce()) -> (Observed, Value) {
            let query = || {
                let mut saved = crate::load_saved(&self.config).unwrap();
                // homevpn status처럼 응답 없는 터널은 이 답에서만 막힌 것으로 바꾼다.
                if let Some(saved) = saved.as_mut().filter(|_| !self.responding) {
                    if saved.state == State::Connected {
                        saved.state = State::Blocked;
                    }
                }
                let status = crate::plan::status(saved.as_ref(), None, self.blocked);
                meanwhile();
                let status = serde_json::to_value(status).unwrap();
                Ok((Observed::deserialize(&status).unwrap(), status))
            };
            let observe = self.commands.observe_with(&self.config, || false, query);
            observe.unwrap()
        }

        fn state(&self) -> State {
            self.observe(|| ()).0.state
        }
    }

    impl Drop for Running {
        fn drop(&mut self) {
            if let Some((_, child)) = lock(&self.commands.connection).as_mut() {
                let _ = child.kill();
            }
            let _ = std::fs::remove_dir_all(&self.config.state_dir);
        }
    }

    /// 새 연결이 소유권을 얻고 아직 상태를 쓰지 않은 사이에 읽히는 것은 앞 연결의 상태다.
    #[test]
    fn a_state_left_by_the_previous_connection_is_starting() {
        for left in [State::Blocked, State::Connected, State::Connecting] {
            let mut running = Running::new("left-state");
            running.saved.error = Some("까닭".into());
            running.store(left);
            running.commands.remember_state_file(&running.config);
            let (observed, status) = running.observe(|| ());
            assert!(observed.starting, "{left:?}");
            assert_eq!(status["state"], "CONNECTING");
            assert_eq!(status["error"], Value::Null);
            let seen = requests::check_disconnect(Some(&observed), State::Connecting);
            assert_eq!(seen, Ok(true));
        }
        // 앞에 파일이 없던 것도 아직 쓰지 않은 것이다.
        let running = Running::new("left-nothing");
        running.commands.remember_state_file(&running.config);
        assert!(running.observe(|| ()).0.starting);
    }

    /// 그 사이 조회가 없었고 글이 같아도 다시 저장했으면 이 연결이 쓴 것이다. 조회가 파일을 열어 두어도 저장된다.
    #[test]
    fn the_same_blocked_state_written_again_is_blocked() {
        let mut running = Running::new("same-state");
        running.store(State::Blocked);
        let path = crate::state_path(&running.config);
        let before = std::fs::read(&path).unwrap();
        running.commands.remember_state_file(&running.config);
        assert_eq!(running.state(), State::Connecting);
        let open = File::open(&path).unwrap();
        running.store(State::Blocked);
        drop(open);
        assert_eq!(std::fs::read(&path).unwrap(), before);
        let (observed, _) = running.observe(|| ());
        assert!(!observed.starting);
        assert_eq!(observed.state, State::Blocked);
    }

    /// 상태를 읽은 뒤에 저장한 것을 보고 앞 연결의 상태를 이 연결의 것으로 답하지 않는다.
    #[test]
    fn a_state_written_during_the_query_is_not_mixed_with_the_old_one() {
        let mut running = Running::new("during-query");
        running.store(State::Blocked);
        running.commands.remember_state_file(&running.config);
        let store = || crate::store(&running.config, &running.saved).unwrap();
        assert!(running.observe(store).0.starting);
        assert_eq!(running.state(), State::Blocked);
    }

    #[test]
    fn the_release_gets_the_last_trusted_state_dir() {
        assert_eq!(release_arguments(None), ["service", "release"]);
        let running = Running::new("remembered-dir");
        assert!(lock(&running.commands.state_dir).is_none());
        running.state();
        let state_dir = lock(&running.commands.state_dir).clone().unwrap();
        assert_eq!(
            release_arguments(Some(&state_dir)),
            ["service", "release", state_dir.to_str().unwrap()]
        );
        assert_eq!(state_dir, running.config.state_dir);
    }

    /// 상태를 쓰지 못하고 멈춘 연결은 다시 연결로 끝낼 수 있어야 한다.
    #[test]
    fn a_connection_that_never_writes_its_state_can_be_replaced() {
        let mut running = Running::new("stuck");
        running.store(State::Blocked);
        running.commands.remember_state_file(&running.config);
        running.launched(FIRST_STATE_LIMIT - Duration::from_secs(5));
        assert_eq!(running.plan().unwrap_err().kind, Some(Kind::Busy));
        running.launched(FIRST_STATE_LIMIT);
        assert_eq!(running.plan(), Ok(ConnectPlan::Replace));
        // 연결하거나 복구하던 상태로 남았으면 살아 있는 연결로 보여 끝내지 않는다.
        for left in [State::Connecting, State::Recovering] {
            running.store(left);
            running.commands.remember_state_file(&running.config);
            running.launched(FIRST_STATE_LIMIT);
            assert_eq!(running.state(), left);
            assert!(running.plan().is_err(), "{left:?}");
        }
    }

    /// 파일에 남은 CONNECTED는 앞 연결의 것이다. 멈춘 새 연결을 스스로 복구할 연결로 보면 안 되고, 정말 연결된 뒤의 끊김은 복구를 기다려야 한다.
    #[test]
    fn only_a_connection_that_wrote_connected_is_awaited() {
        let mut running = Running::new("left-connected");
        running.responding = false;
        running.store(State::Connected);
        running.commands.remember_state_file(&running.config);
        running.launched(FIRST_STATE_LIMIT - Duration::from_secs(5));
        assert!(running.observe(|| ()).0.starting);
        running.launched(FIRST_STATE_LIMIT);
        let (observed, status) = running.observe(|| ());
        assert_eq!(status["state"], "BLOCKED");
        assert!(!observed.awaiting_recovery);
        assert_eq!(running.plan(), Ok(ConnectPlan::Replace));

        running.store(State::Connected);
        for ago in [Duration::ZERO, FIRST_STATE_LIMIT] {
            running.launched(ago);
            let (observed, status) = running.observe(|| ());
            assert_eq!(status["state"], "BLOCKED");
            assert!(observed.awaiting_recovery);
            assert_eq!(running.plan().unwrap_err().kind, Some(Kind::Busy));
        }
    }

    #[test]
    fn the_first_state_is_awaited_longer_than_the_connect_request() {
        assert!(FIRST_STATE_LIMIT > START_LIMIT + STATUS_TIMEOUT);
    }

    /// 상태를 쓰기 전이어도 차단이 사라져 있으면 그대로 알린다.
    #[test]
    fn a_missing_block_is_not_hidden_as_starting() {
        let mut running = Running::new("no-block");
        running.store(State::Blocked);
        running.commands.remember_state_file(&running.config);
        assert!(running.observe(|| ()).0.starting);
        running.blocked = false;
        let (observed, status) = running.observe(|| ());
        let answer = status_answer(&observed, status);
        assert_eq!(answer["pending"], Value::Null);
        assert_eq!(answer["status"]["state"], "BLOCKED");
        assert_eq!(answer["status"]["killswitch_active"], false);
    }

    /// 서비스가 다시 시작해 앞 파일을 모르면 읽은 그대로 답한다.
    #[test]
    fn without_the_memory_the_state_is_reported_as_read() {
        let mut running = Running::new("no-memory");
        running.store(State::Blocked);
        let (observed, status) = running.observe(|| ());
        assert_eq!(observed.state, State::Blocked);
        // 소유권을 쥔 프로세스가 없으면 몰라도 아직 쓰지 않은 것이다.
        let query = || Ok((observed, status));
        let asked = (running.commands).observe_with(&running.config, || true, query);
        assert!(asked.unwrap().0.starting);
    }

    #[test]
    fn records_without_an_exit_are_still_read() {
        let started: Started = serde_json::from_str(r#"{"pid":1,"created":2}"#).unwrap();
        assert_eq!(started.exit, "");
    }

    #[test]
    fn pending_work_is_reported_instead_of_status() {
        let commands = Commands::default();
        let pending = Pending::set(&commands.pending, json!({"command": "disconnect"}));
        assert_eq!(
            commands.status().unwrap(),
            json!({"pending": {"command": "disconnect"}, "status": null})
        );
        let again = commands.disconnect(State::Connected);
        assert_eq!(again.unwrap_err().kind, Some(Kind::Busy));
        drop(pending);
        assert!(lock(&commands.pending).is_none());
    }

    #[test]
    fn waiting_query_sees_the_accepted_connect() {
        // connect가 정하는 동안 기다리던 조회는, 받아들인 뒤 새로 조회하지 않고 연결 중이라고 답해야 한다.
        let commands = Commands::default();
        let deciding = lock(&commands.last);
        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| commands.query());
            std::thread::sleep(POLL);
            let _pending = Pending::set(&commands.pending, json!({"command": "connect"}));
            drop(deciding);
            let answer = waiting.join().unwrap();
            assert_eq!(answer.err(), Some(json!({"command": "connect"})));
        });
        assert!(lock(&commands.last).is_none());
    }

    #[test]
    fn unreadable_config_still_tells_whether_traffic_is_blocked() {
        for kind in [Kind::NoConfig, Kind::BadConfig] {
            let failure = Failure::new(kind, "이유");
            for active in [true, false] {
                let response = failed(&failure, || Ok(active));
                assert_eq!(response["killswitch_active"], active);
                assert!(response["connection_process"].is_boolean());
            }
            let unknown = failed(&failure, || Err("확인 못 함".into()));
            assert_eq!(unknown, json!({"error": "확인 못 함", "kind": null}));
        }
        let busy = failed(&Failure::new(Kind::Busy, "이유"), || Ok(true));
        assert!(busy.get("killswitch_active").is_none());
    }

    #[test]
    fn malformed_requests_get_an_error() {
        let answer: Value = serde_json::from_str(&Commands::default().answer(b"{}")).unwrap();
        assert_eq!(answer["ok"], false);
        assert_eq!(answer["kind"], Value::Null);
    }
}
