//! 이 사용자의 레지스트리(HKCU)에서 하는 일 셋: Windows 시작 시 실행, 알림에 보일 앱 이름, 작업 표시줄의 밝기 읽기.
//! 관리자 권한이 필요한 곳은 건드리지 않는다.

use std::path::Path;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyW, RegDeleteKeyValueW, RegDeleteKeyW, RegGetValueW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// 개발 빌드는 설치된 앱의 등록을 덮어쓰지 않게 값의 이름을 가른다(앱 ID와 같은 규칙).
const RUN_NAME: &str = crate::shell::APP_ID;
const THEME_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
/// 읽는 문자열 값의 최대 길이(UTF-16 단위). 이보다 긴 값은 없는 것으로 본다.
const STRING_LIMIT: usize = 1024;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn app_id_key(app_id: &str) -> String {
    format!(r"Software\Classes\AppUserModelId\{app_id}")
}

/// 시작 시 실행에 등록하는 명령. 경로에 빈칸이 있어도 되게 따옴표로 싸고, 창 없이 뜨게 한다.
fn run_command(executable: &Path) -> String {
    format!("\"{}\" --hidden", executable.display())
}

fn read_string(key: &str, name: &str) -> Option<String> {
    let mut buffer = [0u16; STRING_LIMIT];
    let mut bytes = size_of_val(&buffer) as u32;
    // SAFETY: 문자열은 0으로 끝나고, 버퍼의 크기를 바이트로 넘긴다.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(key).as_ptr(),
            wide(name).as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    let length = buffer.iter().position(|unit| *unit == 0)?;
    (status == ERROR_SUCCESS).then(|| String::from_utf16_lossy(&buffer[..length]))
}

fn read_number(key: &str, name: &str) -> Option<u32> {
    let mut value = 0u32;
    let mut bytes = size_of::<u32>() as u32;
    // SAFETY: 문자열은 0으로 끝나고, 받는 곳은 u32 하나다.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(key).as_ptr(),
            wide(name).as_ptr(),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&raw mut value).cast(),
            &mut bytes,
        )
    };
    (status == ERROR_SUCCESS).then_some(value)
}

fn write_string(key: &str, name: &str, value: &str) -> bool {
    let data = wide(value);
    let mut opened: HKEY = null_mut();
    // SAFETY: 문자열은 0으로 끝나고, 연 키는 아래에서 닫는다.
    unsafe {
        if RegCreateKeyW(HKEY_CURRENT_USER, wide(key).as_ptr(), &mut opened) != ERROR_SUCCESS {
            return false;
        }
        let status = RegSetValueExW(
            opened,
            wide(name).as_ptr(),
            0,
            REG_SZ,
            data.as_ptr().cast(),
            size_of_val(data.as_slice()) as u32,
        );
        RegCloseKey(opened);
        status == ERROR_SUCCESS
    }
}

fn delete_value(key: &str, name: &str) {
    // SAFETY: 문자열은 0으로 끝난다.
    unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, wide(key).as_ptr(), wide(name).as_ptr()) };
}

/// 등록된 명령이 이 실행 파일의 것인지. Windows의 경로는 대소문자를 가리지 않는다.
fn same_command(registered: &str, ours: &str) -> bool {
    registered.to_lowercase() == ours.to_lowercase()
}

/// 지금 이 실행 파일이 시작 시 실행에 등록돼 있다. 다른 경로의 등록은 꺼진 것으로 본다(켜면 덮어쓴다).
pub fn autostart() -> bool {
    let ours = std::env::current_exe().map(|path| run_command(&path));
    let registered = read_string(RUN_KEY, RUN_NAME);
    matches!((registered, ours), (Some(registered), Ok(ours)) if same_command(&registered, &ours))
}

/// 바꾼 뒤 다시 읽어 바란 대로 됐는지 돌려준다.
pub fn set_autostart(on: bool) -> bool {
    if !on {
        delete_value(RUN_KEY, RUN_NAME);
        return !autostart();
    }
    let Ok(path) = std::env::current_exe() else {
        return false;
    };
    let written = write_string(RUN_KEY, RUN_NAME, &run_command(&path));
    let registered = autostart();
    if written && !registered {
        // 읽어서 확인하지 못한 값(너무 긴 경로)을 남기면 스위치로도 --forget으로도 지울 수 없다.
        delete_value(RUN_KEY, RUN_NAME);
    }
    registered
}

/// 작업 표시줄이 밝다. 값이 없으면(옛 Windows) 어두운 것으로 본다.
pub fn light_taskbar() -> bool {
    read_number(THEME_KEY, "SystemUsesLightTheme") == Some(1)
}

/// 알림과 Windows 설정의 알림 목록에 보일 이름. 설치 프로그램 없이 띄운 앱도 제 이름으로 알리게 한다.
pub fn register_app_id(app_id: &str, display_name: &str) {
    let key = app_id_key(app_id);
    if read_string(&key, "DisplayName").as_deref() != Some(display_name) {
        write_string(&key, "DisplayName", display_name);
    }
}

/// 이 앱이 사용자 레지스트리에 쓴 것을 지운다(`--forget`). 제거 프로그램이 앱을 끝낸 뒤에 부른다
/// (떠 있는 앱은 다시 켤 때까지 알림의 이름을 잃는다).
pub fn forget(app_id: &str) {
    // 다른 경로의 실행 파일(설치된 앱과 개발 빌드)이 등록한 것은 두고 간다.
    if autostart() {
        delete_value(RUN_KEY, RUN_NAME);
    }
    // SAFETY: 문자열은 0으로 끝난다.
    unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, wide(&app_id_key(app_id)).as_ptr()) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 시작_시_실행의_명령은_경로를_따옴표로_싸고_창_없이_띄운다() {
        let path = Path::new(r"C:\Program Files\HomeVPN\homevpn-app.exe");
        assert_eq!(
            run_command(path),
            r#""C:\Program Files\HomeVPN\homevpn-app.exe" --hidden"#
        );
        assert!(same_command(
            &run_command(path),
            &run_command(Path::new(r"c:\program files\homevpn\HOMEVPN-APP.EXE"))
        ));
        assert!(!same_command(
            &run_command(path),
            r#""C:\other\homevpn-app.exe" --hidden"#
        ));
    }
}
