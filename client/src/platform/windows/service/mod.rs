//! Windows 서비스. 일반 권한의 화면이 파이프로 보낸 요청을 받아 연결과 해제를 대신 실행한다.
//! 부팅하면 저절로 뜨지만 연결은 시작하지 않는다. 멈춰도 연결 프로세스와 차단은 그대로 남는다.

mod access;
mod commands;
mod pipe;
mod requests;

use crate::net::{self, wide};
use access::User;
pub use access::{check_admin_only, check_state_dir};
pub use commands::stop_starting;
use commands::Commands;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use windows_sys::core::PWSTR;
use windows_sys::Win32::Foundation::{
    ERROR_FAILED_SERVICE_CONTROLLER_CONNECT, ERROR_SERVICE_EXISTS, ERROR_SERVICE_NOT_ACTIVE,
    NO_ERROR,
};
use windows_sys::Win32::Security::DACL_SECURITY_INFORMATION;
use windows_sys::Win32::Storage::FileSystem::{DELETE, WRITE_DAC};
use windows_sys::Win32::System::Services::*;

const NAME: &str = "HomeVPN";
/// 서비스가 죽으면 다시 띄운다. 연결은 다시 하지 않는다.
const RESTART_DELAY_MS: u32 = 1000;
const FAILURE_RESET_SECONDS: u32 = 3600;
/// 서비스가 뜨거나 멈추기를, 연결 프로세스가 끝나기를 기다리는 시간.
const STATE_TIMEOUT: Duration = Duration::from_secs(30);

/// 등록된 명령줄에서 읽은 사용자. 명령줄은 관리자만 바꿀 수 있다.
static USER: OnceLock<User> = OnceLock::new();
/// SCM이 준 상태 핸들. 닫지 않는다.
static STATUS: AtomicPtr<std::ffi::c_void> = AtomicPtr::new(null_mut());

struct Handle(SC_HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseServiceHandle(self.0) };
    }
}

fn opened(call: &str, handle: SC_HANDLE) -> Result<Handle, String> {
    if handle.is_null() {
        return Err(net::os_error(call, std::io::Error::last_os_error()));
    }
    Ok(Handle(handle))
}

fn checked(call: &str, result: i32) -> Result<(), String> {
    if result == 0 {
        return Err(net::os_error(call, std::io::Error::last_os_error()));
    }
    Ok(())
}

fn last_code() -> u32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32
}

fn report(state: SERVICE_STATUS_CURRENT_STATE) {
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: if state == SERVICE_RUNNING {
            SERVICE_ACCEPT_STOP
        } else {
            0
        },
        dwWin32ExitCode: NO_ERROR,
        ..Default::default()
    };
    unsafe { SetServiceStatus(STATUS.load(Ordering::Relaxed), &status) };
}

unsafe extern "system" fn on_control(
    control: u32,
    _event: u32,
    _data: *mut std::ffi::c_void,
    _context: *mut std::ffi::c_void,
) -> u32 {
    if control == SERVICE_CONTROL_STOP {
        // 멈춤을 알리면 run의 디스패처가 돌아와 프로세스가 끝난다.
        report(SERVICE_STOPPED);
    }
    NO_ERROR
}

unsafe extern "system" fn service_main(_count: u32, _arguments: *mut PWSTR) {
    let handle = RegisterServiceCtrlHandlerExW(wide(NAME).as_ptr(), Some(on_control), null());
    if handle.is_null() {
        std::process::exit(1);
    }
    STATUS.store(handle, Ordering::Relaxed);
    // 멈춤을 알리지 않고 끝나야 SCM이 비정상 종료로 보고 다시 띄운다.
    let instances = USER
        .get()
        .ok_or_else(|| "사용자가 없음".to_string())
        .and_then(|user| net::security_attributes(&user.pipe_descriptor()))
        .and_then(|security| pipe::create(pipe::NAME, &security).map_err(|error| error.to_string()))
        .unwrap_or_else(|_| std::process::exit(1));
    let commands: &'static Commands = Box::leak(Box::default());
    for instance in instances {
        std::thread::spawn(move || loop {
            if instance.serve(|line| commands.answer(line)).is_err() {
                // 붙자마자 끊는 상대가 이어져도 CPU를 다 쓰지 않는다.
                std::thread::sleep(Duration::from_millis(50));
            }
        });
    }
    report(SERVICE_RUNNING);
    commands::keep_running_connection();
}

pub fn run(sid: &str) -> Result<ExitCode, String> {
    use_default_config();
    let _ = USER.set(User::parse(sid)?);
    // 스레드 하나만 죽은 채 도는 서비스가 되지 않게 전체를 끝낸다. SCM이 다시 띄운다.
    std::panic::set_hook(Box::new(|_| std::process::exit(1)));
    let mut name = wide(NAME);
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: name.as_mut_ptr(),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW::default(),
    ];
    if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_FAILED_SERVICE_CONTROLLER_CONNECT as i32) {
            return Err("service run은 Windows 서비스 관리자만 실행한다".into());
        }
        return Err(net::os_error("StartServiceCtrlDispatcherW", error));
    }
    Ok(ExitCode::SUCCESS)
}

fn manager(access: u32) -> Result<Handle, String> {
    opened("OpenSCManagerW", unsafe {
        OpenSCManagerW(null(), null(), access)
    })
}

/// 지금 실행 파일을 서비스로 등록하고 시작한다. sid의 사용자는 관리자 승인 없이 연결하고 해제할 수 있게 된다.
/// 설정과 연결은 건드리지 않는다.
pub fn install(sid: &str) -> Result<ExitCode, String> {
    use_default_config();
    let user = User::parse(sid)?;
    user.check_exists()?;
    let program =
        std::env::current_exe().map_err(|error| format!("실행 파일 경로 확인 실패: {error}"))?;
    // SYSTEM으로 도는 파일이다. 일반 사용자가 바꿀 수 있는 곳에서 등록하면 그 사용자가 SYSTEM 권한을 얻는다.
    let real = |path: &std::path::Path| std::fs::canonicalize(path).ok();
    let protected = std::env::var_os("ProgramFiles")
        .and_then(|directory| real(directory.as_ref()))
        .zip(real(&program))
        .is_some_and(|(directory, program)| program.starts_with(directory));
    if !protected {
        return Err(format!(
            "{}는 Program Files 아래가 아니라 서비스로 등록하지 않음",
            program.display()
        ));
    }
    check_files()?;
    let mut command_line = vec![u16::from(b'"')];
    command_line.extend(program.as_os_str().encode_wide());
    command_line.extend(wide(&format!("\" service run {}", user.sid())));
    let manager = manager(SC_MANAGER_CREATE_SERVICE)?;
    let service = unsafe {
        CreateServiceW(
            manager.0,
            wide(NAME).as_ptr(),
            wide(NAME).as_ptr(),
            SERVICE_CHANGE_CONFIG
                | SERVICE_START
                | SERVICE_STOP
                | SERVICE_QUERY_STATUS
                | DELETE
                | WRITE_DAC,
            SERVICE_WIN32_OWN_PROCESS,
            SERVICE_AUTO_START,
            SERVICE_ERROR_NORMAL,
            command_line.as_ptr(),
            null(),
            null_mut(),
            null(),
            null(),
            null(),
        )
    };
    if service.is_null() && last_code() == ERROR_SERVICE_EXISTS {
        return Err("HomeVPN 서비스가 이미 있음".into());
    }
    let service = opened("CreateServiceW", service)?;
    let configured = configure(&service, &user).and_then(|()| {
        checked("StartServiceW", unsafe {
            StartServiceW(service.0, 0, null())
        })?;
        // 시작 명령이 받아들여져도 파이프를 만들지 못하면 바로 죽고, 되풀이해 다시 뜬다.
        wait_for(&service, SERVICE_RUNNING)
    });
    if let Err(error) = configured {
        let _ = stop(&service);
        unsafe { DeleteService(service.0) };
        return Err(format!("{error}. 서비스 등록을 되돌림"));
    }
    crate::log("서비스 등록하고 시작함");
    Ok(ExitCode::SUCCESS)
}

fn configure(service: &Handle, user: &User) -> Result<(), String> {
    let mut description =
        wide("HomeVPN 화면의 요청을 받아 연결하고 해제합니다. 멈춰도 연결과 차단은 유지됩니다.");
    let description = SERVICE_DESCRIPTIONW {
        lpDescription: description.as_mut_ptr(),
    };
    let mut actions = [SC_ACTION {
        Type: SC_ACTION_RESTART,
        Delay: RESTART_DELAY_MS,
    }];
    // 마지막 동작이 되풀이되므로 하나면 된다.
    let failure = SERVICE_FAILURE_ACTIONSW {
        dwResetPeriod: FAILURE_RESET_SECONDS,
        cActions: actions.len() as u32,
        lpsaActions: actions.as_mut_ptr(),
        ..Default::default()
    };
    checked("서비스 설명 쓰기", unsafe {
        ChangeServiceConfig2W(
            service.0,
            SERVICE_CONFIG_DESCRIPTION,
            (&raw const description).cast(),
        )
    })?;
    checked("서비스 다시 시작 설정", unsafe {
        ChangeServiceConfig2W(
            service.0,
            SERVICE_CONFIG_FAILURE_ACTIONS,
            (&raw const failure).cast(),
        )
    })?;
    let security = net::security_attributes(&user.service_descriptor())?;
    checked("서비스 권한 설정", unsafe {
        SetServiceObjectSecurity(
            service.0,
            DACL_SECURITY_INFORMATION,
            security.lpSecurityDescriptor,
        )
    })
}

/// 서비스를 멈추고, 연결과 차단을 푼 뒤 등록을 지운다. 해제하지 못하면 등록을 남긴다.
/// 차단을 남긴 채 지우면 인터넷이 막힌 PC에 풀 프로그램이 없게 된다.
/// 종료 코드: 0 지움, 2(Err) 실패, 3 풀었지만 디스크에 저장하지 못해 등록을 남김. 0이 아니면 설치 프로그램은 파일을 지우지 않는다.
pub fn uninstall() -> Result<ExitCode, String> {
    use_default_config();
    let manager = manager(SC_MANAGER_CONNECT)?;
    let service = opened("OpenServiceW", unsafe {
        OpenServiceW(
            manager.0,
            wide(NAME).as_ptr(),
            SERVICE_CHANGE_CONFIG | SERVICE_STOP | SERVICE_QUERY_STATUS | DELETE,
        )
    })?;
    // 해제하는 동안 정한 사용자가 다시 시작하면 지운 뒤에도 서비스가 남아 연결을 받는다.
    set_start_type(&service, SERVICE_DISABLED)?;
    if let Err(error) = stop(&service).and_then(|()| release()) {
        return Err(format!(
            "{error}. 차단이 남아 있을 수 있어 서비스 등록을 지우지 않음.{} HomeVPN 서비스를 시작해 앱에서 해제한 뒤 다시 service uninstall할 것",
            restore_start_type(&service)
        ));
    }
    if let Err(error) = net::save_killswitch() {
        crate::log(&format!(
            "차단은 풀었지만 디스크에 저장하지 못해 서비스 등록을 지우지 않음({error}). 서비스는 멈춰 있음. 곧바로 PC가 꺼지면 다시 켰을 때 막혀 있을 수 있음.{} 잠시 뒤 다시 service uninstall하고, 그래도 안 되면 Windows를 다시 시작한 뒤 할 것",
            restore_start_type(&service)
        ));
        return Ok(ExitCode::from(3));
    }
    if let Err(error) = trusted_config().and_then(|config| commands::forget_record(&config)) {
        crate::log(&format!(
            "남은 연결 기록이 있는지 확인하거나 지우지 못함({error}). service check가 계속 2면 관리자 창에서 상태 폴더의 service-connect.json을 지울 것"
        ));
    }
    checked("DeleteService", unsafe { DeleteService(service.0) }).map_err(|error| {
        format!(
            "{error}. 차단은 풀었지만 서비스 등록을 지우지 못함. 서비스는 멈춰 있음.{} 잠시 뒤 다시 service uninstall하고, 그래도 안 되면 Windows를 다시 시작한 뒤 할 것",
            restore_start_type(&service)
        )
    })?;
    crate::log("서비스를 지움");
    match net::forget_kept_adapter() {
        Ok(true) => {}
        Ok(false) => crate::log(
            "드라이버를 붙들고 있는 homevpn 프로세스와 'HomeVPN Keep' 어댑터는 Windows를 다시 시작하면 없어짐. 작업 관리자에서 끝내지 말 것",
        ),
        Err(error) => crate::log(&format!("쥐던 어댑터의 등록을 지우지 못함: {error}")),
    }
    Ok(ExitCode::SUCCESS)
}

/// 설치 프로그램이 파일을 바꾸거나 지우기 전에 묻는다. 설정이 없거나 서비스가 멈춰 있어도 답한다.
/// 설정과 차단은 바꾸지 않고, 없다고 답하기 전에 이미 바뀐 차단 설정을 디스크에 내려쓰기만 한다.
/// 종료 코드: 0 남은 차단과 연결 프로세스가 없음, 1 있음, 2(Err) 확인하거나 저장하지 못함. 이 명령을 모르는 이전 판도 2로 끝난다.
/// 서비스가 멈춘 뒤의 답만 쓴다. 그래도 서비스가 멈추기 직전에 띄우고 기록하지 못한 연결은 보지 못할 수 있어, 사이를 두고 두 번 묻는다.
pub fn check() -> Result<ExitCode, String> {
    use_default_config();
    // 읽기만 하므로 trusted_config를 쓰지 않는다. 폴더의 권한이 어긋났다고 기록을 건너뛰면 도는 연결을 놓친다.
    let config = crate::load_config()
        .map_err(|error| crate::log(&format!("{error}. 서비스의 연결 기록은 보지 못함")))
        .ok();
    if !anything_left(config.as_ref())? {
        net::save_killswitch().map_err(|error| {
            format!("남은 차단은 없지만 그것을 디스크에 저장하지 못함: {error}. 관리자 창이 아니면 관리자 창에서 다시 할 것")
        })?;
        // 저장하는 동안 연결이 시작됐을 수 있다.
        if !anything_left(config.as_ref())? {
            crate::log("남은 차단과 연결 프로세스가 없음");
            return Ok(ExitCode::SUCCESS);
        }
    }
    crate::log("차단이나 연결 프로세스가 남아 있음");
    Ok(ExitCode::from(1))
}

/// 필터를 마지막에 본다. 먼저 보면 그 뒤에 차단을 걸고 끝난 연결을 놓친다.
fn anything_left(config: Option<&crate::config::Config>) -> Result<bool, String> {
    any_found([
        config.map_or(Ok(false), commands::recorded_running),
        net::holder_present(),
        net::killswitch_leftover(),
    ])
}

/// 하나라도 있으면 나머지를 확인하지 못했어도 있는 것이다. 없다고는 모두 확인했을 때만 답한다.
fn any_found(answers: [Result<bool, String>; 3]) -> Result<bool, String> {
    if answers.contains(&Ok(true)) {
        return Ok(true);
    }
    answers
        .into_iter()
        .find_map(Result::err)
        .map_or(Ok(false), Err)
}

/// 등록을 남길 때 부팅하면 다시 뜨게 한다. 되돌리지 못하면 할 일을 돌려준다.
fn restore_start_type(service: &Handle) -> String {
    set_start_type(service, SERVICE_AUTO_START).map_or_else(
        |error| format!(" {error}. 시작 유형이 '사용 안 함'으로 남아 자동으로 바꿔야 서비스를 시작할 수 있음."),
        |()| String::new(),
    )
}

fn set_start_type(service: &Handle, start_type: SERVICE_START_TYPE) -> Result<(), String> {
    checked("서비스 시작 유형 바꾸기", unsafe {
        ChangeServiceConfigW(
            service.0,
            SERVICE_NO_CHANGE,
            start_type,
            SERVICE_NO_CHANGE,
            null(),
            null(),
            null_mut(),
            null(),
            null(),
            null(),
            null(),
        )
    })
}

/// 서비스는 환경 변수를 물려받지 않아 늘 기본 설정을 읽는다. 등록하고 지울 때도 같은 설정을 본다.
fn use_default_config() {
    std::env::remove_var("HOMEVPN_CONFIG");
}

/// 서비스가 SYSTEM으로 실행하고 읽고 쓰는 곳을 일반 사용자가 바꿀 수 있으면 그 사용자가 SYSTEM 권한을 얻는 셈이다.
/// 읽기만 해도 가짜 상태를 보이거나 다른 파일의 내용을 오류 문장으로 흘릴 수 있다.
/// 설치한 뒤에도 바뀔 수 있으므로 등록할 때와 요청마다 본다. 이미 도는 연결 프로세스는 다시 보지 않는다.
fn check_files() -> Result<(), String> {
    let program =
        std::env::current_exe().map_err(|error| format!("실행 파일 경로 확인 실패: {error}"))?;
    // 실행 파일 옆에 새 DLL을 넣을 수 있어도 안 된다.
    access::check_program(program.parent().ok_or("프로그램 폴더를 알 수 없음")?)?;
    access::check_program(&program)?;
    access::check_program(&program.with_file_name("wireguard.dll"))?;
    let config = std::path::PathBuf::from(crate::config_path());
    let directory = config.parent().ok_or("설정 폴더를 알 수 없음")?;
    access::check_admin_only(directory)?;
    access::check_contents(directory)?;
    if !config.exists() {
        return Ok(());
    }
    let config = crate::load_config()?;
    config.check_names()?;
    let state = &config.state_dir;
    let inside = state.starts_with(directory)
        && !state
            .components()
            .any(|part| part == std::path::Component::ParentDir);
    if !inside {
        return Err(format!(
            "state_dir {}가 설정 폴더 {} 아래가 아니라 서비스가 쓰지 않음(대소문자도 같아야 함)",
            state.display(),
            directory.display()
        ));
    }
    // CA나 키를 바꿔 놓으면 다른 곳을 집으로 믿고 연결한다. 설정 폴더 밖에 있을 수도 있다.
    let home_files = config.homes.values().flat_map(|home| {
        [
            &home.control_ca,
            &home.control_certificate,
            &home.control_key,
        ]
    });
    for file in home_files.chain([&config.private_key_file]) {
        // 아직 없는 파일은 만들 수 있는 사람을 본다. 없다는 것은 연결할 때 알린다.
        let missing = !file.exists();
        let place = file.parent().filter(|_| missing).unwrap_or(file);
        access::check_admin_only(place)?;
    }
    Ok(())
}

fn trusted_config() -> Result<crate::config::Config, String> {
    check_files()?;
    crate::load_config()
}

fn stop(service: &Handle) -> Result<(), String> {
    let mut status = SERVICE_STATUS::default();
    if unsafe { ControlService(service.0, SERVICE_CONTROL_STOP, &mut status) } == 0
        && last_code() != ERROR_SERVICE_NOT_ACTIVE
    {
        return Err(net::os_error(
            "서비스 멈추기",
            std::io::Error::last_os_error(),
        ));
    }
    wait_for(service, SERVICE_STOPPED)
}

fn wait_for(service: &Handle, state: SERVICE_STATUS_CURRENT_STATE) -> Result<(), String> {
    let mut status = SERVICE_STATUS::default();
    let deadline = Instant::now() + STATE_TIMEOUT;
    loop {
        checked("QueryServiceStatus", unsafe {
            QueryServiceStatus(service.0, &mut status)
        })?;
        if status.dwCurrentState == state {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(if state == SERVICE_STOPPED {
                "서비스가 멈추지 않음"
            } else {
                "서비스가 뜨지 않음"
            }
            .into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn release() -> Result<(), String> {
    match trusted_config() {
        Ok(config) => crate::disconnect(&config).map(|_| ()),
        Err(error) => {
            crate::log(&format!("{error}. 차단만 풀고 상태 파일은 남김"));
            release_without_config(None).map(|_| ())
        }
    }
}

/// 설정을 읽지 못하거나 믿을 수 없어도 연결과 차단은 풀 수 있다. 상태 파일은 그 폴더를 알 때만 지운다.
pub fn release_without_config(state_dir: Option<&Path>) -> Result<ExitCode, String> {
    let released = net::stop_holder(STATE_TIMEOUT).and_then(|()| net::remove_killswitch());
    forget_released_state(released, state_dir, check_state_dir)?;
    Ok(ExitCode::SUCCESS)
}

/// 연결을 끝내고 차단까지 지운 뒤에만 상태 파일을 지운다. 소유권을 쥐고 있어 그 파일을 쓸 다른 연결은 없다.
/// 그 사이 폴더를 믿을 수 없게 됐으면 파일을 그대로 남긴다. 해제는 이미 됐으므로 지우지 못해도 실패가 아니다.
fn forget_released_state(
    released: Result<(), String>,
    state_dir: Option<&Path>,
    trusted: impl FnOnce(&Path, &[PathBuf]) -> Result<(), String>,
) -> Result<(), String> {
    released?;
    let Some(state_dir) = state_dir else {
        return Ok(());
    };
    let path = crate::state_file_in(state_dir);
    let forgotten = trusted(state_dir, std::slice::from_ref(&path))
        .and_then(|()| crate::forget_state(&path, |_| Ok(()), crate::log));
    if let Err(error) = forgotten {
        crate::log(&format!("상태 파일을 남김: {error}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_left_only_when_every_answer_is_no() {
        let unknown = || Err("확인 못 함".to_string());
        assert_eq!(any_found([Ok(false), Ok(false), Ok(false)]), Ok(false));
        for place in 0..3 {
            let mut answers = [Ok(false), Ok(false), Ok(false)];
            answers[place] = unknown();
            assert_eq!(any_found(answers), unknown());
            let mut answers = [unknown(), unknown(), unknown()];
            answers[place] = Ok(true);
            assert_eq!(any_found(answers), Ok(true));
        }
    }

    #[test]
    fn the_state_is_forgotten_only_after_a_release_in_a_trusted_folder() {
        let (config, saved) = crate::tests::state_fixture("release");
        let directory = Some(config.state_dir.as_path());
        let path = crate::state_file_in(&config.state_dir);
        crate::store(&config, &saved).unwrap();
        let before = std::fs::read(&path).unwrap();
        let unchanged = || std::fs::read(&path).is_ok_and(|now| now == before);

        let failed = || Err("차단이 남음".to_string());
        assert_eq!(
            forget_released_state(failed(), directory, |_, _| Ok(())),
            failed()
        );
        assert!(unchanged());
        assert_eq!(forget_released_state(Ok(()), None, |_, _| Ok(())), Ok(()));
        assert!(unchanged());
        // 임시 폴더는 일반 사용자가 바꿀 수 있다.
        assert_eq!(
            forget_released_state(Ok(()), directory, check_state_dir),
            Ok(())
        );
        assert!(unchanged());

        assert_eq!(
            forget_released_state(Ok(()), directory, |_, _| Ok(())),
            Ok(())
        );
        assert!(!path.exists());
        std::fs::remove_dir_all(&config.state_dir).unwrap();
    }
}
