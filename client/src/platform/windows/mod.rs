//! Windows에서 시스템에 실제로 적용하는 부분. 지금은 WFP 차단표와 상태 파일만 있다.
//! 터널(WireGuardNT), 경로, DNS, 검증은 아직 없어서 connect는 차단표를 건 뒤 BLOCKED로 끝난다(M5 W3에서 채운다).

mod rules;
mod wfp;

use crate::config::Exit;
use std::fs;
use std::io::Write;
use std::net::Ipv4Addr;
use std::path::Path;
use std::time::Duration;

/// Windows에는 resolv.conf가 없다. DNS는 W3에서 터널 어댑터에만 넣으므로 되돌릴 원본도 없다.
pub const RESOLV_CONF: &str = "(Windows에는 resolv.conf가 없음)";

const NO_TUNNEL: &str = "Windows 터널은 아직 없음(M5 W3)";

/// 임시 파일에 쓰고 디스크에 내린 뒤 이름을 바꾼다. std의 rename은 Windows에서 기존 파일을 바꿔 넣는다.
/// 디렉터리는 std로 fsync할 수 없다. 권한은 디렉터리에서 물려받는다(상태 파일에는 비밀값이 없다).
pub fn write_private_durable(directory: &Path, path: &Path, text: &str) -> std::io::Result<()> {
    let temporary = path.with_extension("tmp");
    fs::create_dir_all(directory)?;
    let mut file = fs::File::create(&temporary)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    fs::rename(&temporary, path)
}

pub fn apply_killswitch(exit: &Exit) -> Result<(), String> {
    wfp::apply(&rules::killswitch_rules(exit.endpoint))
}

/// 재부팅 뒤에도 영구 필터는 남지만, 다른 프로그램이 지웠을 수 있어 보고 전에 실제로 확인한다.
pub fn killswitch_present() -> bool {
    wfp::present()
}

/// 없어도 성공한다. 앱이 만든 provider, sublayer, 필터만 지운다.
pub fn remove_killswitch() -> Result<(), String> {
    wfp::remove()
}

pub fn setup_tunnel(_exit: &Exit, _private_key: &[u8; 32]) -> Result<(), String> {
    Err(NO_TUNNEL.into())
}

/// 아직 만드는 터널이 없으니 지울 것도 없다.
pub fn remove_tunnel() -> Result<(), String> {
    Ok(())
}

/// 경로는 W3에서 터널 어댑터와 함께 만든다. 지금은 만드는 경로가 없다.
pub fn remove_routing(_gateway: Option<Ipv4Addr>) {}

pub fn setup_routing(_gateway: Ipv4Addr) -> Result<(), String> {
    Err(NO_TUNNEL.into())
}

pub fn read_resolv_conf() -> Result<String, String> {
    Err(NO_TUNNEL.into())
}

pub fn write_resolv_conf(_text: &str) -> Result<(), String> {
    Err(NO_TUNNEL.into())
}

pub fn handshake_done(_exit: &Exit) -> Result<bool, String> {
    Err(NO_TUNNEL.into())
}

pub fn ping(_address: Ipv4Addr) -> bool {
    false
}

pub fn egress_ip(_exit: &Exit, _timeout: Duration) -> Result<Ipv4Addr, String> {
    Err(NO_TUNNEL.into())
}
