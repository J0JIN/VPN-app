//! 서비스에 말을 걸 수 있는 사용자. 설치할 때 정한 계정 하나와 SYSTEM, 관리자뿐이다.

use crate::net::{os_error, wide};
use std::path::{Component, Path, PathBuf, Prefix};
use windows_sys::Win32::Foundation::{LocalFree, ERROR_SUCCESS, GENERIC_ALL, GENERIC_WRITE};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSidToSidW, GetNamedSecurityInfoW, SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    GetAce, LookupAccountSidW, SidTypeUser, ACCESS_ALLOWED_ACE, ACE_HEADER, ACL,
    DACL_SECURITY_INFORMATION, INHERIT_ONLY_ACE, OWNER_SECURITY_INFORMATION, PSID,
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_APPEND_DATA, FILE_DELETE_CHILD, FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA,
    FILE_WRITE_EA, WRITE_DAC, WRITE_OWNER,
};
use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};

/// SYSTEM, Administrators, TrustedInstaller
const ADMINISTRATORS: [&str; 3] = [
    "S-1-5-18",
    "S-1-5-32-544",
    "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464",
];
/// 만든 사람에게 주는 권한. 만들 수 있는 것이 관리자뿐이면 관리자만 받는다.
const CREATOR_OWNER: &str = "S-1-3-0";
const WRITING: u32 = GENERIC_ALL
    | GENERIC_WRITE
    | DELETE
    | WRITE_DAC
    | WRITE_OWNER
    | FILE_WRITE_DATA
    | FILE_APPEND_DATA
    | FILE_WRITE_EA
    | FILE_WRITE_ATTRIBUTES
    | FILE_DELETE_CHILD;
/// 위쪽 폴더에서 아래 폴더를 지우거나 이름을 바꿀 수 있는 권한.
const REPLACING: u32 = GENERIC_ALL | DELETE | WRITE_DAC | WRITE_OWNER | FILE_DELETE_CHILD;
const ACCESS_ALLOWED: u8 = 0;
const ACCESS_DENIED: u8 = 1;

/// 파이프를 읽고 쓰는 권한. FILE_GENERIC_READ | FILE_GENERIC_WRITE에서 인스턴스를 만드는 권한
/// (FILE_CREATE_PIPE_INSTANCE, 0x4)을 뺐다. 있으면 그 사용자가 서비스인 척할 수 있다.
const PIPE_CLIENT: &str = "0x12019b";

/// Windows 계정의 SID. SDDL에 그대로 넣으므로 글자를 검사한 것만 만든다.
#[derive(Debug, Clone, PartialEq)]
pub struct User(String);

impl User {
    /// 계정(로컬·도메인 S-1-5-21, Microsoft Entra S-1-12-1)만 받는다. Everyone 같은 그룹은 거부한다.
    pub fn parse(sid: &str) -> Result<Self, String> {
        let account = ["S-1-5-21-", "S-1-12-1-"]
            .iter()
            .find_map(|prefix| sid.strip_prefix(prefix));
        let valid = account.is_some_and(|parts| {
            parts
                .split('-')
                .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
        });
        if !valid {
            return Err(format!("사용자 계정의 SID가 아님: {sid}"));
        }
        Ok(User(sid.into()))
    }

    /// 이 PC에 있는 사용자인지. 같은 모양의 그룹(예: Domain Users)을 가려낸다.
    pub fn check_exists(&self) -> Result<(), String> {
        let mut sid = std::ptr::null_mut();
        if unsafe { ConvertStringSidToSidW(wide(&self.0).as_ptr(), &mut sid) } == 0 {
            return Err(os_error("SID 해석", std::io::Error::last_os_error()));
        }
        let (mut name, mut domain) = ([0u16; 256], [0u16; 256]);
        let (mut name_length, mut domain_length) = (name.len() as u32, domain.len() as u32);
        let mut kind = 0;
        let found = unsafe {
            LookupAccountSidW(
                std::ptr::null(),
                sid,
                name.as_mut_ptr(),
                &mut name_length,
                domain.as_mut_ptr(),
                &mut domain_length,
                &mut kind,
            )
        };
        let error = std::io::Error::last_os_error();
        unsafe { LocalFree(sid) };
        if found == 0 {
            return Err(os_error("SID의 계정 찾기", error));
        }
        if kind != SidTypeUser {
            return Err("SID가 사용자 하나를 가리키지 않음".into());
        }
        Ok(())
    }

    pub fn sid(&self) -> &str {
        &self.0
    }

    pub fn pipe_descriptor(&self) -> String {
        format!("D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;{PIPE_CLIENT};;;{})", self.0)
    }

    /// Windows가 서비스에 주는 기본 권한에 이 사용자의 시작(RP)만 더한다. 중지와 설정 변경은 관리자만 한다.
    pub fn service_descriptor(&self) -> String {
        format!(
            "D:(A;;CCLCSWRPWPDTLOCRRC;;;SY)(A;;CCDCLCSWRPWPDTLOCRSDRCWDWO;;;BA)(A;;CCLCSWLOCRRC;;;IU)(A;;CCLCSWLOCRRC;;;SU)(A;;RP;;;{})",
            self.0
        )
    }
}

fn sid_text(sid: PSID) -> String {
    let mut text = std::ptr::null_mut();
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
        return String::new();
    }
    let length = (0..)
        .take_while(|&index| unsafe { *text.add(index) } != 0)
        .count();
    let sid = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, length) });
    unsafe { LocalFree(text.cast()) };
    sid
}

/// 관리자와 SYSTEM만 바꿀 수 있는 파일이나 폴더인지. 새로 생길 파일이 물려받을 권한도 본다.
/// 위쪽 폴더는 이 경로를 다른 것으로 바꿔치기할 수 없는지만 본다. 새 파일을 만드는 것은 괜찮다(C:\ProgramData).
pub fn check_admin_only(path: &Path) -> Result<(), String> {
    check(path, WRITING, true)?;
    upper_places(path).try_for_each(|parent| check(parent, REPLACING, false))
}

/// Windows가 있는 드라이브의 최상위는 뺀다. 그것을 바꿀 수 있으면 Windows 폴더도 바꿀 수 있고, 소유자가 Everyone인 PC가 있다.
fn upper_places(path: &Path) -> impl Iterator<Item = &Path> {
    path.ancestors()
        .skip(1)
        .filter(|parent| parent.parent().is_some() || !is_system_root(parent))
}

/// Windows가 있는 드라이브의 최상위인지. 환경 변수는 사용자가 바꿀 수 있어 관리자만 바꾸는 레지스트리에서 읽는다.
/// 읽지 못하면 false라서 최상위도 검사한다.
fn is_system_root(root: &Path) -> bool {
    let Some(Component::Prefix(prefix)) = root.components().next() else {
        return false;
    };
    let (Prefix::Disk(drive) | Prefix::VerbatimDisk(drive)) = prefix.kind() else {
        return false;
    };
    let mut text = [0u16; 260];
    let mut size = std::mem::size_of_val(&text) as u32;
    let code = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            wide(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion").as_ptr(),
            wide("SystemRoot").as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            text.as_mut_ptr().cast(),
            &mut size,
        )
    };
    code == ERROR_SUCCESS
        && String::from_utf16_lossy(&text[..2])
            .eq_ignore_ascii_case(&format!("{}:", char::from(drive)))
}

/// 연결이 상태를 쓸 폴더와 그 안에 쓸 파일(written). 아직 없으면 있는 가장 가까운 위 폴더에서 권한을 물려받아 생긴다.
/// 폴더를 관리자만 바꿀 수 있으면 다른 파일을 이 이름으로 바꿔 넣을 수 없다. 그래서 쓰지 않는 파일(키 등)은 보지 않는다.
pub fn check_state_dir(directory: &Path, written: &[PathBuf]) -> Result<(), String> {
    let parent = |part| part == Component::ParentDir;
    if !directory.is_absolute() || directory.components().any(parent) {
        return Err(format!(
            "state_dir {}는 ..이 없는 절대 경로여야 함",
            directory.display()
        ));
    }
    let missing = |path: &Path| matches!(std::fs::symlink_metadata(path), Err(error) if error.kind() == std::io::ErrorKind::NotFound);
    let place = directory
        .ancestors()
        .find(|path| !missing(path))
        .unwrap_or(directory);
    check_admin_only(place)?;
    written
        .iter()
        .try_for_each(|path| match check(path, WRITING, true) {
            Err(_) if missing(path) => Ok(()),
            checked => checked,
        })
}

/// 폴더 안에 이미 있는 것도 모두 관리자만 바꿀 수 있는지. 옮겨 온 파일은 옛 권한을 그대로 가진다.
pub fn check_contents(directory: &Path) -> Result<(), String> {
    let failed = |error| format!("{} 읽기 실패: {error}", directory.display());
    for entry in std::fs::read_dir(directory).map_err(failed)? {
        let path = entry.map_err(failed)?.path();
        let checked = check(&path, WRITING, true);
        // 연결 프로세스가 상태를 바꿔 쓰는 동안 임시 파일은 사라질 수 있다.
        let Ok(found) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        checked?;
        if found.is_dir() {
            check_contents(&path)?;
        }
    }
    Ok(())
}

fn check(path: &Path, forbidden: u32, inherited: bool) -> Result<(), String> {
    let refused = |reason: String| {
        Err(format!(
            "{}를 관리자만 바꿀 수 있어야 씀: {reason}. 관리자만 쓰는 폴더(예: C:\\ProgramData\\HomeVPN)로 복사하고 설정의 경로를 고치거나, 소유자를 Administrators로 바꾸고 다른 계정의 권한을 읽기까지 모두 지울 것(docs/usage.md의 Windows 준비)",
            path.display()
        ))
    };
    // 링크와 정션은 가리키는 곳과 따로 바꿀 수 있다.
    match std::fs::symlink_metadata(path) {
        Ok(found) if found.is_symlink() => return refused("다른 곳을 가리키는 링크".into()),
        Ok(_) => {}
        Err(error) => return refused(error.to_string()),
    }
    let mut owner = std::ptr::null_mut();
    let mut acl = std::ptr::null_mut();
    let mut descriptor = std::ptr::null_mut();
    let code = unsafe {
        GetNamedSecurityInfoW(
            wide(&path.to_string_lossy()).as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            std::ptr::null_mut(),
            &mut acl,
            std::ptr::null_mut(),
            &mut descriptor,
        )
    };
    if code != ERROR_SUCCESS {
        return refused(std::io::Error::from_raw_os_error(code as i32).to_string());
    }
    let owner = sid_text(owner);
    let holders = unsafe { holders(acl, forbidden, inherited) };
    unsafe { LocalFree(descriptor) };
    // 소유자는 권한 목록에 없어도 권한을 바꿀 수 있다.
    if !ADMINISTRATORS.contains(&owner.as_str()) {
        return refused(format!("소유자가 {owner}"));
    }
    match holders.as_deref() {
        None => refused("권한 목록이 없거나 읽을 수 없음".into()),
        Some([]) => Ok(()),
        Some(holders) => refused(format!("{}가 바꿀 수 있음", holders.join(", "))),
    }
}

/// 관리자 말고 이 권한을 가진 SID. 목록이 없거나(누구나 가능) 모르는 종류의 허용이 있으면 None.
/// inherited면 아래에 물려주기만 하는 권한도 센다.
unsafe fn holders(acl: *const ACL, forbidden: u32, inherited: bool) -> Option<Vec<String>> {
    let mut holders = Vec::new();
    for index in 0..acl.as_ref()?.AceCount {
        let mut entry = std::ptr::null_mut();
        if GetAce(acl, index.into(), &mut entry) == 0 {
            return None;
        }
        let header = *entry.cast::<ACE_HEADER>();
        match header.AceType {
            ACCESS_DENIED => continue,
            ACCESS_ALLOWED => {}
            _ => return None,
        }
        if !inherited && u32::from(header.AceFlags) & INHERIT_ONLY_ACE != 0 {
            continue;
        }
        let entry = entry.cast::<ACCESS_ALLOWED_ACE>();
        let sid = sid_text((&raw mut (*entry).SidStart).cast());
        let trusted = ADMINISTRATORS.contains(&sid.as_str()) || sid == CREATOR_OWNER;
        if (*entry).Mask & forbidden != 0 && !trusted {
            holders.push(sid);
        }
    }
    Some(holders)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_accounts_only() {
        let local = "S-1-5-21-1111111111-2222222222-3333333333-1001";
        assert_eq!(User::parse(local).unwrap().sid(), local);
        assert!(User::parse("S-1-12-1-1-2-3-4").is_ok());
        for refused in [
            "",
            "S-1-1-0",
            "S-1-5-11",
            "S-1-5-32-545",
            "S-1-5-21-",
            "S-1-5-21-1--2",
            "WD",
            "S-1-5-21-1)(A;;GA;;;WD",
        ] {
            assert!(User::parse(refused).is_err(), "{refused}");
        }
    }

    #[test]
    fn only_places_that_users_cannot_change_are_trusted() {
        let system = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        assert_eq!(check_admin_only(&system.join(r"System32\drivers")), Ok(()));
        // 위쪽 폴더로는 괜찮다. 일반 사용자는 새 폴더만 만들 수 있고 있는 것을 바꾸지는 못한다.
        let program_data = std::path::PathBuf::from(std::env::var_os("ProgramData").unwrap());
        assert_eq!(check(&program_data, REPLACING, false), Ok(()));
        // C:\Users\All Users는 C:\ProgramData를 가리키는 링크다.
        let link = system.with_file_name("Users").join("All Users");
        assert!(check(&link, REPLACING, false).unwrap_err().contains("링크"));
        // 폴더 안에 사용자의 파일이 하나라도 있으면 거부한다.
        assert_eq!(
            check_contents(&system.join(r"System32\drivers\etc")),
            Ok(())
        );
        let directory = std::env::temp_dir().join(format!("homevpn-access-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        assert_eq!(check_contents(&directory), Ok(()));
        std::fs::write(directory.join("state.json"), "").unwrap();
        let refused = check_contents(&directory);
        std::fs::remove_dir_all(&directory).unwrap();
        assert!(refused.unwrap_err().contains("state.json"));
        // 일반 사용자가 새 파일을 만들 수 있는 곳, 사용자의 폴더, 없는 곳
        assert!(check_admin_only(&program_data).is_err());
        assert!(check_admin_only(&std::env::temp_dir()).is_err());
        assert!(check_admin_only(Path::new(r"C:\없는 폴더")).is_err());
    }

    #[test]
    fn a_state_dir_is_accepted_only_where_it_stays_trusted() {
        let system = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        let trusted = system.join(r"System32\drivers\etc");
        let hosts = trusted.join("hosts");
        let absent = trusted.join("없음");
        assert_eq!(check_state_dir(&trusted, &[hosts, absent]), Ok(()));
        // 안에 일반 사용자가 바꿀 수 있는 것(Temp)이 있어도 쓰지 않는 이름이면 괜찮고, 쓰는 이름이면 거부한다.
        assert_eq!(check_state_dir(&system, &[system.join("win.ini")]), Ok(()));
        let refused = check_state_dir(&system, &[system.join("Temp")]).unwrap_err();
        assert!(refused.contains("Temp"), "{refused}");
        // 쓰는 이름의 파일이 사용자 소유인 때
        let owned = std::env::temp_dir().join(format!("homevpn-owned-{}", std::process::id()));
        std::fs::write(&owned, "").unwrap();
        let refused = check_state_dir(&trusted, std::slice::from_ref(&owned));
        std::fs::remove_file(&owned).unwrap();
        assert!(refused.unwrap_err().contains("homevpn-owned"));
        // 아직 없으면 위 폴더를 본다.
        assert_eq!(check_state_dir(&trusted.join(r"없음\state"), &[]), Ok(()));
        let program_data = std::path::PathBuf::from(std::env::var_os("ProgramData").unwrap());
        assert!(check_state_dir(&program_data.join("homevpn-없음"), &[]).is_err());
        assert!(check_state_dir(&std::env::temp_dir(), &[]).is_err());
        for refused in [Path::new("state"), &trusted.join(r"..\etc")] {
            let error = check_state_dir(refused, &[]).unwrap_err();
            assert!(error.contains("절대 경로"), "{error}");
        }
    }

    #[test]
    fn only_the_root_of_the_windows_drive_is_skipped() {
        let windows = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        let root = windows.ancestors().last().unwrap();
        assert!(is_system_root(root));
        let verbatim = format!(r"\\?\{}", root.display());
        assert!(is_system_root(Path::new(&verbatim)));
        let other = if root.starts_with("D:") {
            r"E:\"
        } else {
            r"D:\"
        };
        for path in [other, r"\\server\share\", r"\", ""] {
            assert!(!is_system_root(Path::new(path)), "{path}");
        }
        let places = |root: &Path| upper_places(&root.join(r"a\b")).count();
        assert_eq!((places(root), places(Path::new(other))), (1, 2));
    }

    /// 값만 견준다. 폴더를 거슬러 오르는 순서와 링크 처리는 보지 않는다.
    #[test]
    fn the_unblock_script_has_the_same_accounts_and_rights() {
        let script = include_str!("../../../../../scripts/windows-unblock.ps1");
        for sid in ADMINISTRATORS.iter().chain([&CREATOR_OWNER]) {
            assert!(script.contains(&format!("'{sid}'")), "{sid}");
        }
        for mask in [WRITING, REPLACING] {
            assert!(script.contains(&format!("0x{mask:X}")), "0x{mask:X}");
        }
    }

    #[test]
    fn descriptors_are_valid_and_give_the_user_little() {
        let user = User::parse("S-1-5-21-1111111111-2222222222-3333333333-1001").unwrap();
        for descriptor in [user.pipe_descriptor(), user.service_descriptor()] {
            crate::net::security_attributes(&descriptor).unwrap();
        }
        assert!(user
            .service_descriptor()
            .ends_with("(A;;RP;;;S-1-5-21-1111111111-2222222222-3333333333-1001)"));
        let access = u32::from_str_radix(PIPE_CLIENT.trim_start_matches("0x"), 16).unwrap();
        assert_eq!(access & 0x4, 0, "인스턴스 만들기");
        assert_eq!(access & 0x000d_0000, 0, "삭제, 권한 바꾸기, 소유자 바꾸기");
    }
}
