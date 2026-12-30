//! WireGuardNT(wireguard.dll)를 부른다. DLL은 실행 파일 옆에 둔다(scripts/fetch-wireguard-nt.ps1).
//! 구조체와 상수는 wireguard.h(GPL-2.0 OR MIT)에서 옮겼다. 키 교환과 암호화는 드라이버가 한다.

use super::wide;
use crate::config::Exit;
use std::ffi::{c_void, CStr};
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use windows_sys::core::{BOOL, GUID};
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_DevNode_Status, CM_Locate_DevNodeW, CM_Uninstall_DevNode, CM_LOCATE_DEVNODE_NORMAL,
    CM_LOCATE_DEVNODE_PHANTOM, CR_NO_SUCH_DEVNODE, CR_SUCCESS,
};
use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, HMODULE};
use windows_sys::Win32::NetworkManagement::Ndis::NET_LUID_LH;
use windows_sys::Win32::Networking::WinSock::{
    AF_INET, IN_ADDR, IN_ADDR_0, SOCKADDR_IN, SOCKADDR_INET,
};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_WITH_ALTERED_SEARCH_PATH,
};

type Handle = *mut c_void;

const INTERFACE_HAS_PRIVATE_KEY: u32 = 1 << 1;
const INTERFACE_REPLACE_PEERS: u32 = 1 << 3;
const PEER_HAS_PUBLIC_KEY: u32 = 1 << 0;
const PEER_HAS_PERSISTENT_KEEPALIVE: u32 = 1 << 2;
const PEER_HAS_ENDPOINT: u32 = 1 << 3;
const PEER_REPLACE_ALLOWED_IPS: u32 = 1 << 5;
const ADAPTER_STATE_DOWN: i32 = 0;
const ADAPTER_STATE_UP: i32 = 1;
const PERSISTENT_KEEPALIVE_SECONDS: u16 = 25;
/// 강제로 끝낸 프로세스의 어댑터가 사라지기를 기다리는 시간. 가상 머신에서 최대 4.54초 남았다.
const LEFTOVER_TIMEOUT: Duration = Duration::from_secs(5);
const STILL_PRESENT: &str = "앞 연결의 WireGuard 어댑터가 아직 남아 있음. 잠시 뒤 다시 연결하고, 되풀이되면 PC를 다시 시작할 것";

#[repr(C, align(8))]
#[derive(Clone, Copy)]
struct Interface {
    flags: u32,
    listen_port: u16,
    private_key: [u8; 32],
    public_key: [u8; 32],
    peers_count: u32,
}

#[repr(C, align(8))]
#[derive(Clone, Copy)]
struct Peer {
    flags: u32,
    reserved: u32,
    public_key: [u8; 32],
    preshared_key: [u8; 32],
    persistent_keepalive: u16,
    endpoint: SOCKADDR_INET,
    tx_bytes: u64,
    rx_bytes: u64,
    /// 1601-01-01 UTC부터의 100ns 단위. 0이면 핸드셰이크 전이다.
    last_handshake: u64,
    allowed_ips_count: u32,
}

/// C에서는 주소가 IN_ADDR·IN6_ADDR 공용체다. 크기와 위치만 맞으면 되므로 바이트 배열로 둔다.
#[repr(C, align(8))]
#[derive(Clone, Copy)]
struct AllowedIp {
    address: [u8; 16],
    address_family: u16,
    cidr: u8,
    flags: u32,
}

/// 드라이버에 넘기는 설정. 인터페이스 뒤에 피어, 피어 뒤에 그 피어의 허용 주소가 이어진다.
#[repr(C)]
struct Configuration {
    interface: Interface,
    peer: Peer,
    allowed_ip: AllowedIp,
}

struct Library {
    create_adapter: unsafe extern "system" fn(*const u16, *const u16, *const GUID) -> Handle,
    open_adapter: unsafe extern "system" fn(*const u16) -> Handle,
    close_adapter: unsafe extern "system" fn(Handle),
    get_adapter_luid: unsafe extern "system" fn(Handle, *mut NET_LUID_LH),
    set_configuration: unsafe extern "system" fn(Handle, *const c_void, u32) -> BOOL,
    get_configuration: unsafe extern "system" fn(Handle, *mut c_void, *mut u32) -> BOOL,
    set_adapter_state: unsafe extern "system" fn(Handle, i32) -> BOOL,
}

fn last_error() -> std::io::Error {
    std::io::Error::last_os_error()
}

unsafe fn symbol<T: Copy>(module: HMODULE, name: &CStr) -> Result<T, String> {
    let function = GetProcAddress(module, name.as_ptr().cast())
        .ok_or_else(|| format!("wireguard.dll에 {name:?}가 없음"))?;
    // 같은 크기의 함수 포인터 사이의 변환이다. 서명은 wireguard.h와 같다.
    Ok(std::mem::transmute_copy(&function))
}

fn load() -> Result<Library, String> {
    let path = std::env::current_exe()
        .map_err(|error| format!("실행 파일 경로 확인 실패: {error}"))?
        .with_file_name("wireguard.dll");
    let wide_path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // 전체 경로로 불러 검색 경로의 다른 DLL을 잡지 않는다.
    let module = unsafe {
        LoadLibraryExW(
            wide_path.as_ptr(),
            std::ptr::null_mut(),
            LOAD_WITH_ALTERED_SEARCH_PATH,
        )
    };
    if module.is_null() {
        return Err(format!(
            "{} 로드 실패: {}. scripts/fetch-wireguard-nt.ps1로 받아 실행 파일 옆에 둘 것",
            path.display(),
            last_error()
        ));
    }
    unsafe {
        Ok(Library {
            create_adapter: symbol(module, c"WireGuardCreateAdapter")?,
            open_adapter: symbol(module, c"WireGuardOpenAdapter")?,
            close_adapter: symbol(module, c"WireGuardCloseAdapter")?,
            get_adapter_luid: symbol(module, c"WireGuardGetAdapterLUID")?,
            set_configuration: symbol(module, c"WireGuardSetConfiguration")?,
            get_configuration: symbol(module, c"WireGuardGetConfiguration")?,
            set_adapter_state: symbol(module, c"WireGuardSetAdapterState")?,
        })
    }
}

fn library() -> Result<&'static Library, String> {
    // 실패는 남기지 않는다. 드라이버를 쥐는 프로세스는 오래 떠 있으면서 다시 해 본다.
    static LIBRARY: OnceLock<Library> = OnceLock::new();
    if let Some(library) = LIBRARY.get() {
        return Ok(library);
    }
    let library = load()?;
    Ok(LIBRARY.get_or_init(|| library))
}

/// WireGuardNT 어댑터 핸들. 놓으면 닫힌다. 만든 핸들을 닫으면 어댑터가 지워지고, 연 핸들은 놓기만 한다.
pub struct Adapter {
    library: &'static Library,
    handle: Handle,
}

// 핸들은 드라이버 객체를 가리킬 뿐이고, 한 번에 한 스레드만 쓰도록 호출하는 쪽이 Mutex로 감싼다.
unsafe impl Send for Adapter {}

/// 연결된 채 PC가 꺼지거나 연결 프로세스가 갑자기 끝나면 같은 GUID의 장치 등록이 남는다.
/// 그대로 만들면 드라이버(WireGuardNT 1.1)가 잠깐 올라왔다 내려갈 수 있고, 그때 Windows가 멈출 수 있다. 등록을 먼저 지운다.
pub fn remove_leftover(guid: &GUID) -> Result<(), String> {
    let id = wide(&device_id(guid));
    let mut device = 0;
    let mut find = |flags| unsafe { CM_Locate_DevNodeW(&mut device, id.as_ptr(), flags) };
    // 방금 끝난 연결 프로세스의 어댑터는 Windows가 곧 내린다. 살아 있는 장치는 지우지 않는다.
    let deadline = Instant::now() + LEFTOVER_TIMEOUT;
    loop {
        match find(CM_LOCATE_DEVNODE_NORMAL) {
            CR_NO_SUCH_DEVNODE => break,
            CR_SUCCESS if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            CR_SUCCESS => return Err(STILL_PRESENT.into()),
            code => return Err(leftover_error("찾기", code)),
        }
    }
    match find(CM_LOCATE_DEVNODE_PHANTOM) {
        CR_SUCCESS => {}
        CR_NO_SUCH_DEVNODE => return Ok(()),
        code => return Err(leftover_error("찾기", code)),
    }
    // 찾은 뒤에 다른 프로세스가 같은 GUID로 만들었으면 살아 있는 장치다.
    let (mut status, mut problem) = (0, 0);
    if unsafe { CM_Get_DevNode_Status(&mut status, &mut problem, device, 0) } == CR_SUCCESS {
        return Err(STILL_PRESENT.into());
    }
    // 그 사이 wireguard.dll의 정리가 먼저 지웠으면 할 일이 없다.
    match unsafe { CM_Uninstall_DevNode(device, 0) } {
        CR_SUCCESS | CR_NO_SUCH_DEVNODE => Ok(()),
        code => Err(leftover_error("지우기", code)),
    }
}

/// 이 GUID의 어댑터가 살아 있는지. 확인하지 못하면 None. wireguard.dll을 부르지 않아 드라이버를 올리거나 내리지 않는다.
pub fn present(guid: &GUID) -> Option<bool> {
    let id = wide(&device_id(guid));
    let mut device = 0;
    match unsafe { CM_Locate_DevNodeW(&mut device, id.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) } {
        CR_SUCCESS => Some(true),
        CR_NO_SUCH_DEVNODE => Some(false),
        _ => None,
    }
}

fn leftover_error(action: &str, code: u32) -> String {
    format!("앞 연결이 남긴 WireGuard 장치 {action} 실패(CONFIGRET {code}). 되풀이되면 PC를 다시 시작할 것")
}

/// wireguard.dll이 이 GUID로 만드는 장치의 이름.
fn device_id(guid: &GUID) -> String {
    let [a, b, c, d, e, f, g, h] = guid.data4;
    format!(
        "SWD\\WIREGUARD\\{{{:08X}-{:04X}-{:04X}-{a:02X}{b:02X}-{c:02X}{d:02X}{e:02X}{f:02X}{g:02X}{h:02X}}}",
        guid.data1, guid.data2, guid.data3
    )
}

impl Adapter {
    pub fn create(name: &str, guid: &GUID) -> Result<Self, String> {
        let library = library()?;
        remove_leftover(guid)?;
        let handle =
            unsafe { (library.create_adapter)(wide(name).as_ptr(), wide(name).as_ptr(), guid) };
        if handle.is_null() {
            return Err(format!("WireGuard 어댑터 만들기 실패: {}", last_error()));
        }
        Ok(Adapter { library, handle })
    }

    /// 다른 프로세스가 만든 어댑터를 연다. 없으면 None.
    pub fn open(name: &str) -> Result<Option<Self>, String> {
        let library = library()?;
        let handle = unsafe { (library.open_adapter)(wide(name).as_ptr()) };
        Ok((!handle.is_null()).then_some(Adapter { library, handle }))
    }

    pub fn luid(&self) -> u64 {
        let mut luid = NET_LUID_LH { Value: 0 };
        unsafe {
            (self.library.get_adapter_luid)(self.handle, &mut luid);
            luid.Value
        }
    }

    /// 피어는 게이트웨이 하나(모든 IPv4 허용)로 바꿔 넣는다.
    pub fn configure(&self, exit: &Exit, private_key: &[u8; 32]) -> Result<(), String> {
        let mut configuration = configuration(exit, private_key);
        let accepted = unsafe {
            (self.library.set_configuration)(
                self.handle,
                (&configuration as *const Configuration).cast(),
                size_of::<Configuration>() as u32,
            )
        };
        let error = last_error();
        // 드라이버에 넘긴 사본을 지운다. 파일에서 읽은 원본까지 지우지는 않는다.
        unsafe { std::ptr::write_volatile(&mut configuration.interface.private_key, [0; 32]) };
        if accepted == 0 {
            return Err(format!("WireGuard 설정 실패: {error}"));
        }
        Ok(())
    }

    /// 개인키와 수신 포트는 그대로 두고 피어만 모두 뺀다.
    pub fn remove_peers(&self) -> Result<(), String> {
        let interface = without_peers();
        let accepted = unsafe {
            (self.library.set_configuration)(
                self.handle,
                (&interface as *const Interface).cast(),
                size_of::<Interface>() as u32,
            )
        };
        if accepted == 0 {
            return Err(format!("WireGuard 피어 빼기 실패: {}", last_error()));
        }
        Ok(())
    }

    pub fn up(&self) -> Result<(), String> {
        if unsafe { (self.library.set_adapter_state)(self.handle, ADAPTER_STATE_UP) } == 0 {
            return Err(format!("WireGuard 어댑터 올리기 실패: {}", last_error()));
        }
        Ok(())
    }

    pub fn down(&self) -> Result<(), String> {
        if unsafe { (self.library.set_adapter_state)(self.handle, ADAPTER_STATE_DOWN) } == 0 {
            return Err(format!("WireGuard 어댑터 내리기 실패: {}", last_error()));
        }
        Ok(())
    }

    /// 이 공개키의 피어와 핸드셰이크한 적이 있는지.
    pub fn handshake_done(&self, public_key: &[u8; 32]) -> Result<bool, String> {
        self.read_configuration(|bytes| peer_handshake_done(bytes, public_key))
    }

    /// WireGuard가 듣는 UDP 포트.
    pub fn listen_port(&self) -> Result<u16, String> {
        self.read_configuration(listen_port)?
            .filter(|port| *port != 0)
            .ok_or_else(|| "WireGuard 수신 포트를 알 수 없음".into())
    }

    fn read_configuration<T>(&self, read: impl Fn(&[u8]) -> T) -> Result<T, String> {
        // 8바이트 정렬을 맞추려고 u64 버퍼를 쓴다.
        let mut buffer = vec![0u64; 64];
        loop {
            let mut bytes = (buffer.len() * 8) as u32;
            let ok = unsafe {
                (self.library.get_configuration)(
                    self.handle,
                    buffer.as_mut_ptr().cast(),
                    &mut bytes,
                )
            };
            if ok != 0 {
                let bytes = unsafe {
                    std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), bytes as usize)
                };
                let result = read(bytes);
                // 드라이버가 개인키도 채워 주므로 놓기 전에 지운다.
                for word in buffer.iter_mut() {
                    unsafe { std::ptr::write_volatile(word, 0) };
                }
                return Ok(result);
            }
            let error = last_error();
            if error.raw_os_error() != Some(ERROR_MORE_DATA as i32) {
                return Err(format!("WireGuard 상태 조회 실패: {error}"));
            }
            buffer.resize((bytes as usize).div_ceil(8), 0);
        }
    }
}

impl Drop for Adapter {
    fn drop(&mut self) {
        unsafe { (self.library.close_adapter)(self.handle) };
    }
}

fn configuration(exit: &Exit, private_key: &[u8; 32]) -> Configuration {
    let endpoint = SOCKADDR_INET {
        Ipv4: SOCKADDR_IN {
            sin_family: AF_INET,
            sin_port: exit.endpoint.port().to_be(),
            sin_addr: IN_ADDR {
                S_un: IN_ADDR_0 {
                    S_addr: u32::from_ne_bytes(exit.endpoint.ip().octets()),
                },
            },
            sin_zero: [0; 8],
        },
    };
    Configuration {
        interface: Interface {
            flags: INTERFACE_HAS_PRIVATE_KEY | INTERFACE_REPLACE_PEERS,
            listen_port: 0,
            private_key: *private_key,
            public_key: [0; 32],
            peers_count: 1,
        },
        peer: Peer {
            flags: PEER_HAS_PUBLIC_KEY
                | PEER_HAS_ENDPOINT
                | PEER_HAS_PERSISTENT_KEEPALIVE
                | PEER_REPLACE_ALLOWED_IPS,
            reserved: 0,
            public_key: exit.public_key,
            preshared_key: [0; 32],
            persistent_keepalive: PERSISTENT_KEEPALIVE_SECONDS,
            endpoint,
            tx_bytes: 0,
            rx_bytes: 0,
            last_handshake: 0,
            allowed_ips_count: 1,
        },
        // 0.0.0.0/0: 모든 IPv4를 이 피어로 보낸다. IPv6는 싣지 않는다(차단표가 막는다).
        allowed_ip: AllowedIp {
            address: [0; 16],
            address_family: AF_INET,
            cidr: 0,
            flags: 0,
        },
    }
}

/// 개인키 표시를 넣지 않아야 드라이버가 있던 키를 그대로 둔다.
fn without_peers() -> Interface {
    Interface {
        flags: INTERFACE_REPLACE_PEERS,
        listen_port: 0,
        private_key: [0; 32],
        public_key: [0; 32],
        peers_count: 0,
    }
}

fn listen_port(bytes: &[u8]) -> Option<u16> {
    let interface = bytes.get(..size_of::<Interface>())?;
    let interface: Interface = unsafe { std::ptr::read_unaligned(interface.as_ptr().cast()) };
    Some(interface.listen_port)
}

/// GetConfiguration이 돌려준 바이트에서 피어를 차례로 읽는다. 피어마다 허용 주소가 뒤따른다.
fn peer_handshake_done(bytes: &[u8], public_key: &[u8; 32]) -> bool {
    let read = |offset: usize, size: usize| bytes.get(offset..offset + size);
    let Some(interface) = read(0, size_of::<Interface>()) else {
        return false;
    };
    let interface: Interface = unsafe { std::ptr::read_unaligned(interface.as_ptr().cast()) };
    let mut offset = size_of::<Interface>();
    for _ in 0..interface.peers_count {
        let Some(peer) = read(offset, size_of::<Peer>()) else {
            return false;
        };
        let peer: Peer = unsafe { std::ptr::read_unaligned(peer.as_ptr().cast()) };
        if peer.public_key == *public_key {
            return peer.last_handshake != 0;
        }
        offset += size_of::<Peer>() + peer.allowed_ips_count as usize * size_of::<AllowedIp>();
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 복구 스크립트가 이 어댑터가 살아 있는지 보고 연결 프로세스를 끝낼지 정한다.
    #[test]
    fn unblock_script_looks_for_the_kept_adapter() {
        let script = include_str!("../../../../scripts/windows-unblock.ps1");
        assert!(script.contains(&device_id(&super::super::KEPT_ADAPTER_GUID)));
    }

    #[test]
    fn device_id_matches_what_windows_registers() {
        // 가상 머신의 설치 기록(setupapi.dev.log)에 남은 이름
        let guid = GUID::from_u128(0x189dd6bb_52a1_4bd9_b013_efa1e822bab4);
        assert_eq!(
            device_id(&guid),
            r"SWD\WIREGUARD\{189DD6BB-52A1-4BD9-B013-EFA1E822BAB4}"
        );
        // 남은 것이 없으면 아무것도 하지 않는다.
        assert_eq!(remove_leftover(&GUID::from_u128(1)), Ok(()));
    }

    /// wireguard.h의 ALIGNED(8) 구조체와 같은 배치인지. 어긋나면 드라이버가 설정을 잘못 읽는다.
    #[test]
    fn layouts_match_wireguard_h() {
        assert_eq!(size_of::<Interface>(), 80);
        assert_eq!(std::mem::offset_of!(Interface, peers_count), 72);
        assert_eq!(size_of::<Peer>(), 136);
        assert_eq!(std::mem::offset_of!(Peer, endpoint), 76);
        assert_eq!(std::mem::offset_of!(Peer, last_handshake), 120);
        assert_eq!(std::mem::offset_of!(Peer, allowed_ips_count), 128);
        assert_eq!(size_of::<SOCKADDR_INET>(), 28);
        assert_eq!(size_of::<AllowedIp>(), 24);
        assert_eq!(std::mem::offset_of!(AllowedIp, flags), 20);
        assert_eq!(size_of::<Configuration>(), 80 + 136 + 24);
    }

    fn exit() -> Exit {
        crate::config::parse(
            r#"{"private_key_file": "k", "state_dir": "s", "connect_timeout_seconds": 5,
                "exits": {"seoul": {"endpoint": "203.0.113.10:51820",
                "public_key": "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=",
                "tunnel_address": "10.66.0.2/32", "tunnel_check_ip": "10.66.0.1",
                "dns": ["10.66.0.1"], "egress_check": "192.0.2.10:80",
                "expected_egress_ip": "203.0.113.10"}}}"#,
        )
        .unwrap()
        .exits["seoul"]
            .clone()
    }

    #[test]
    fn configuration_has_one_full_tunnel_peer() {
        let configuration = configuration(&exit(), &[9; 32]);
        assert_eq!(configuration.interface.peers_count, 1);
        assert_eq!(configuration.interface.private_key, [9; 32]);
        let peer = configuration.peer;
        assert_eq!(peer.public_key[31], 31);
        assert_eq!(peer.allowed_ips_count, 1);
        let endpoint = unsafe { peer.endpoint.Ipv4 };
        assert_eq!(endpoint.sin_family, AF_INET);
        // 네트워크 바이트 순서: 51820 = 0xCA6C
        assert_eq!(endpoint.sin_port.to_ne_bytes(), [0xCA, 0x6C]);
        assert_eq!(
            unsafe { endpoint.sin_addr.S_un.S_addr }.to_ne_bytes(),
            [203, 0, 113, 10]
        );
        assert_eq!(configuration.allowed_ip.cidr, 0);
        assert_eq!(configuration.allowed_ip.address_family, AF_INET);
    }

    #[test]
    fn removing_peers_changes_nothing_else() {
        let interface = without_peers();
        // wireguard.h의 WIREGUARD_INTERFACE_REPLACE_PEERS 하나뿐
        assert_eq!(interface.flags, 1 << 3);
        assert_eq!(interface.peers_count, 0);
    }

    fn bytes_of<T>(value: &T) -> Vec<u8> {
        unsafe { std::slice::from_raw_parts((value as *const T).cast::<u8>(), size_of::<T>()) }
            .to_vec()
    }

    #[test]
    fn reads_listen_port() {
        let mut configuration = configuration(&exit(), &[0; 32]);
        configuration.interface.listen_port = 51000;
        let bytes = bytes_of(&configuration);
        assert_eq!(listen_port(&bytes), Some(51000));
        assert_eq!(listen_port(&bytes[..10]), None);
    }

    #[test]
    fn reads_handshake_of_matching_peer_only() {
        let mut configuration = configuration(&exit(), &[0; 32]);
        let key = configuration.peer.public_key;
        assert!(!peer_handshake_done(&bytes_of(&configuration), &key));
        configuration.peer.last_handshake = 133_000_000_000_000_000;
        let bytes = bytes_of(&configuration);
        assert!(peer_handshake_done(&bytes, &key));
        assert!(!peer_handshake_done(&bytes, &[1; 32]));
        assert!(!peer_handshake_done(&bytes[..100], &key));
    }
}
