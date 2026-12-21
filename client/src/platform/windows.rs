//! Windows 자리. 터널(WireGuardNT), 차단(WFP), DNS는 아직 없다(M5).
//! main이 UNSUPPORTED를 보고 명령 전에 멈추므로 아래 함수는 불리지 않는다. 불려도 시스템을 바꾸지 않고 실패한다.

use crate::config::Exit;
use std::net::Ipv4Addr;
use std::path::Path;
use std::time::Duration;

pub const RESOLV_CONF: &str = "(Windows에는 resolv.conf가 없음)";

pub const UNSUPPORTED: Option<&str> =
    Some("Windows에서는 아직 connect·status·disconnect를 지원하지 않음(M5 진행 중)");

fn unsupported<T>() -> Result<T, String> {
    Err(UNSUPPORTED.unwrap_or_default().into())
}

pub fn write_private_durable(_directory: &Path, _path: &Path, _text: &str) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        UNSUPPORTED.unwrap_or_default(),
    ))
}

pub fn apply_killswitch(_exit: &Exit) -> Result<(), String> {
    unsupported()
}

pub fn killswitch_present() -> bool {
    false
}

pub fn remove_killswitch() -> Result<(), String> {
    unsupported()
}

pub fn setup_tunnel(_exit: &Exit, _private_key: &[u8; 32]) -> Result<(), String> {
    unsupported()
}

pub fn remove_tunnel() -> Result<(), String> {
    unsupported()
}

pub fn remove_routing(_gateway: Option<Ipv4Addr>) {}

pub fn setup_routing(_gateway: Ipv4Addr) -> Result<(), String> {
    unsupported()
}

pub fn read_resolv_conf() -> Result<String, String> {
    unsupported()
}

pub fn write_resolv_conf(_text: &str) -> Result<(), String> {
    unsupported()
}

pub fn handshake_done(_exit: &Exit) -> Result<bool, String> {
    unsupported()
}

pub fn ping(_address: Ipv4Addr) -> bool {
    false
}

pub fn egress_ip(_exit: &Exit, _timeout: Duration) -> Result<Ipv4Addr, String> {
    unsupported()
}
