//! 서비스에 말을 걸 수 있는 사용자. 설치할 때 정한 계정 하나와 SYSTEM, 관리자뿐이다.

use crate::net::{os_error, wide};
use std::path::Path;
use windows_sys::Win32::Foundation::{LocalFree, ERROR_SUCCESS, GENERIC_ALL, GENERIC_WRITE};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSidToSidW, GetNamedSecurityInfoW, SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    GetAce, LookupAccountSidW, SidTypeUser, ACCESS_ALLOWED_ACE, ACE_HEADER, ACL,
    DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, PSID,
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_APPEND_DATA, FILE_DELETE_CHILD, FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA,
    FILE_WRITE_EA, WRITE_DAC, WRITE_OWNER,
};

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
pub fn check_admin_only(path: &Path) -> Result<(), String> {
    let refused = |reason: String| {
        Err(format!(
            "{}를 관리자만 바꿀 수 있어야 서비스로 등록함: {reason}",
            path.display()
        ))
    };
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
    let writers = unsafe { writers(acl) };
    unsafe { LocalFree(descriptor) };
    if !ADMINISTRATORS.contains(&owner.as_str()) {
        return refused(format!("소유자가 {owner}"));
    }
    match writers.as_deref() {
        None => refused("권한 목록이 없거나 읽을 수 없음".into()),
        Some([]) => Ok(()),
        Some(writers) => refused(format!("{}가 쓸 수 있음", writers.join(", "))),
    }
}

/// 관리자 말고 쓰기 권한을 가진 SID. 목록이 없거나(누구나 가능) 모르는 종류의 허용이 있으면 None.
unsafe fn writers(acl: *const ACL) -> Option<Vec<String>> {
    let mut writers = Vec::new();
    for index in 0..acl.as_ref()?.AceCount {
        let mut entry = std::ptr::null_mut();
        if GetAce(acl, index.into(), &mut entry) == 0 {
            return None;
        }
        match (*entry.cast::<ACE_HEADER>()).AceType {
            ACCESS_DENIED => continue,
            ACCESS_ALLOWED => {}
            _ => return None,
        }
        let entry = entry.cast::<ACCESS_ALLOWED_ACE>();
        let sid = sid_text((&raw mut (*entry).SidStart).cast());
        let trusted = ADMINISTRATORS.contains(&sid.as_str()) || sid == CREATOR_OWNER;
        if (*entry).Mask & WRITING != 0 && !trusted {
            writers.push(sid);
        }
    }
    Some(writers)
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
        // 일반 사용자가 새 파일을 만들 수 있는 곳, 사용자의 폴더, 없는 곳
        assert!(check_admin_only(Path::new(&std::env::var_os("ProgramData").unwrap())).is_err());
        assert!(check_admin_only(&std::env::temp_dir()).is_err());
        assert!(check_admin_only(Path::new(r"C:\없는 폴더")).is_err());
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
