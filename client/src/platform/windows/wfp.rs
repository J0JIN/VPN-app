//! WFP(Windows Filtering Platform)에 차단표를 걸고 지운다. 관리자 권한이 필요하다.
//! provider, sublayer, 필터를 모두 영구 객체로 만든다. 프로세스가 죽어도, 재부팅해도 남아 차단이 유지된다.
//! 영구 필터는 BFE가 시작돼야 적용된다. 그 전(TCP/IP 시작~BFE 시작)은 같은 provider의 부팅용 필터가 막는다.
//! 한 provider에 두 종류가 다 있으면 부팅용에서 영구 필터로 넘어가는 사이에 빈틈이 없다(Microsoft Learn, WFP Basic Operation).
//! 터널 허용과 집 출구의 단계별 허용만 dynamic 세션에 둔다. 연결 프로세스가 끝나거나 죽으면 BFE가 지우므로, 같은 LUID를 받은 다른 어댑터로 새지 않는다.
//! 키가 고정돼 있어 앱이 만든 것만 지운다. 손 복구 스크립트(scripts/windows-unblock.ps1)도 같은 키를 쓴다.

use super::rules::{
    tunnel_rules, Condition, Layer, Rule, BLOCK_RULES, BOOT_KEY_STARTS, BOOT_RULES, HOME_KEYS,
    MAX_FILTERS, TUNNEL_KEYS,
};
use super::wide;
use std::ffi::c_void;
use std::mem::zeroed;
use std::ops::Range;
use std::os::windows::ffi::OsStrExt;
use std::ptr::{null, null_mut};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, FWP_E_FILTER_NOT_FOUND, FWP_E_PROVIDER_NOT_FOUND,
    FWP_E_SUBLAYER_NOT_FOUND, HANDLE,
};
use windows_sys::Win32::NetworkManagement::WindowsFilteringPlatform::*;
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegFlushKey, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE,
};
use windows_sys::Win32::System::Rpc::RPC_C_AUTHN_DEFAULT;

const PROVIDER: GUID = GUID::from_u128(0xa78bd86e_cbaa_464d_93f5_5cf6dbafd2fc);
const SUBLAYER: GUID = GUID::from_u128(0x2b8bd9e1_d16d_4636_a0f6_b6087a93ff8a);
/// 필터 키는 이 값의 마지막 바이트에 규칙 번호를 넣는다.
const FILTER_KEY_BASE: u128 = 0x020139e2_3929_4d04_8da8_dbe574433c00;

fn filter_key(index: usize) -> GUID {
    GUID::from_u128(FILTER_KEY_BASE | index as u128)
}

fn check(call: &str, code: u32) -> Result<(), String> {
    match code {
        0 => Ok(()),
        ERROR_ACCESS_DENIED => Err(format!("WFP {call} 실패: 관리자 권한 필요")),
        _ => Err(format!("WFP {call} 실패: 0x{code:08X}")),
    }
}

fn check_ignoring_missing(call: &str, code: u32, missing: i32) -> Result<(), String> {
    if code == missing as u32 {
        Ok(())
    } else {
        check(call, code)
    }
}

/// 다른 프로그램이 WFP 트랜잭션을 쥐고 있을 때 기다리는 시간. 기본값에 맡겼더니 connect가 1분 가까이 멈췄다(가상 머신에서 확인).
const TRANSACTION_WAIT_MILLISECONDS: u32 = 5000;

/// BFE가 영구 필터와 부팅용 필터를 저장하는 키.
const STORE: &str = r"SYSTEM\CurrentControlSet\Services\BFE\Parameters\Policy";
/// RegFlushKey에는 제한 시간이 없다. 가상 머신에서 가장 오래 걸린 것이 0.52초였다.
const FLUSH_WAIT: Duration = Duration::from_secs(5);

/// 바꾼 필터를 디스크에 내려쓴다. Windows는 레지스트리에 바로 쓰지만 디스크에는 늦게 내리므로, 그 사이 전원이 끊기면
/// 재부팅 뒤에 건 차단이 없거나 푼 차단이 되살아난다(가상 머신에서 확인).
pub fn flush() -> Result<String, String> {
    let started = Instant::now();
    within(FLUSH_WAIT, || flush_key(STORE))??;
    Ok(format!(
        "차단 설정을 디스크에 저장함({}ms)",
        started.elapsed().as_millis()
    ))
}

fn flush_key(path: &str) -> Result<(), String> {
    let checked = |call: &str, code: u32| match code {
        0 => Ok(()),
        _ => Err(format!("{call} 실패: 오류 {code}")),
    };
    let mut key: HKEY = null_mut();
    checked("RegOpenKeyExW", unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            wide(path).as_ptr(),
            0,
            KEY_QUERY_VALUE,
            &mut key,
        )
    })?;
    let code = unsafe { RegFlushKey(key) };
    unsafe { RegCloseKey(key) };
    checked("RegFlushKey", code)
}

/// 멈출 수 없는 호출을 제한 시간까지만 기다린다. 넘기면 그 스레드는 호출이 돌아올 때까지 남고,
/// 프로세스와 연결 소유권도 그때까지 남을 수 있다.
fn within<T: Send + 'static>(
    limit: Duration,
    call: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    let (sender, receiver) = mpsc::channel();
    std::thread::Builder::new()
        .spawn(move || {
            let _ = sender.send(call());
        })
        .map_err(|error| format!("스레드 만들기 실패: {error}"))?;
    receiver
        .recv_timeout(limit)
        .map_err(|_| format!("{}초 안에 끝나지 않음", limit.as_secs()))
}

struct Engine(HANDLE);

// BFE와의 RPC 세션 핸들이라 스레드에 묶이지 않는다. 한 번에 한 스레드만 쓰도록 호출하는 쪽이 Mutex로 감싼다.
unsafe impl Send for Engine {}

impl Engine {
    /// dynamic 세션이 아니므로 닫아도 객체가 남는다.
    fn open() -> Result<Self, String> {
        Self::open_session(0)
    }

    fn open_session(flags: u32) -> Result<Self, String> {
        let session = FWPM_SESSION0 {
            flags,
            txnWaitTimeoutInMSec: TRANSACTION_WAIT_MILLISECONDS,
            ..Default::default()
        };
        let mut handle: HANDLE = null_mut();
        let code = unsafe {
            FwpmEngineOpen0(
                null(),
                RPC_C_AUTHN_DEFAULT as u32,
                null(),
                &session,
                &mut handle,
            )
        };
        check("FwpmEngineOpen0", code)?;
        Ok(Engine(handle))
    }

    /// 한 트랜잭션으로 묶는다. 중간에 실패하면 아무것도 바뀌지 않는다.
    fn transaction(&self, work: impl FnOnce(&Engine) -> Result<(), String>) -> Result<(), String> {
        check("FwpmTransactionBegin0", unsafe {
            FwpmTransactionBegin0(self.0, 0)
        })?;
        match work(self) {
            Ok(()) => check("FwpmTransactionCommit0", unsafe {
                FwpmTransactionCommit0(self.0)
            }),
            Err(error) => {
                unsafe { FwpmTransactionAbort0(self.0) };
                Err(error)
            }
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        unsafe { FwpmEngineClose0(self.0) };
    }
}

/// 이 실행 파일의 WFP 응용 프로그램 ID. 필터를 더할 때 복사되므로 트랜잭션이 끝나면 풀어도 된다.
struct AppId(*mut FWP_BYTE_BLOB);

impl AppId {
    fn current() -> Result<Self, String> {
        let path = std::env::current_exe()
            .map_err(|error| format!("실행 파일 경로 확인 실패: {error}"))?;
        let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut blob = null_mut();
        check("FwpmGetAppIdFromFileName0", unsafe {
            FwpmGetAppIdFromFileName0(path.as_ptr(), &mut blob)
        })?;
        Ok(AppId(blob))
    }
}

impl Drop for AppId {
    fn drop(&mut self) {
        unsafe { FwpmFreeMemory0(&mut self.0 as *mut _ as *mut *mut c_void) };
    }
}

fn layer_key(layer: Layer) -> GUID {
    match layer {
        Layer::ConnectV4 => FWPM_LAYER_ALE_AUTH_CONNECT_V4,
        Layer::ConnectV6 => FWPM_LAYER_ALE_AUTH_CONNECT_V6,
        Layer::AcceptV4 => FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V4,
        Layer::AcceptV6 => FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V6,
        Layer::IcmpErrorV4 => FWPM_LAYER_OUTBOUND_ICMP_ERROR_V4,
        Layer::IcmpErrorV6 => FWPM_LAYER_OUTBOUND_ICMP_ERROR_V6,
        Layer::DiscardV4 => FWPM_LAYER_INBOUND_TRANSPORT_V4_DISCARD,
        Layer::DiscardV6 => FWPM_LAYER_INBOUND_TRANSPORT_V6_DISCARD,
        Layer::TransportV4 => FWPM_LAYER_OUTBOUND_TRANSPORT_V4,
        Layer::TransportV6 => FWPM_LAYER_OUTBOUND_TRANSPORT_V6,
    }
}

/// 포인터로 넘기는 조건 값(IPv6 대역, LUID). 필터를 더할 때까지 살아 있어야 하고,
/// Vec이 커지며 옮겨져도 주소가 바뀌지 않게 Box에 담는다.
#[derive(Default)]
#[allow(clippy::vec_box)]
struct ConditionValues {
    networks: Vec<Box<FWP_V6_ADDR_AND_MASK>>,
    luids: Vec<Box<u64>>,
}

fn condition(
    condition: Condition,
    app_id: &AppId,
    values: &mut ConditionValues,
) -> FWPM_FILTER_CONDITION0 {
    let (field_key, match_type, value) = match condition {
        Condition::Loopback | Condition::NotLoopback => (
            FWPM_CONDITION_FLAGS,
            if matches!(condition, Condition::Loopback) {
                FWP_MATCH_FLAGS_ALL_SET
            } else {
                FWP_MATCH_FLAGS_NONE_SET
            },
            FWP_CONDITION_VALUE0 {
                r#type: FWP_UINT32,
                Anonymous: FWP_CONDITION_VALUE0_0 {
                    uint32: FWP_CONDITION_FLAG_IS_LOOPBACK,
                },
            },
        ),
        Condition::Protocol(protocol) => (
            FWPM_CONDITION_IP_PROTOCOL,
            FWP_MATCH_EQUAL,
            FWP_CONDITION_VALUE0 {
                r#type: FWP_UINT8,
                Anonymous: FWP_CONDITION_VALUE0_0 { uint8: protocol },
            },
        ),
        Condition::LocalPort(port) | Condition::RemotePort(port) => (
            if matches!(condition, Condition::LocalPort(_)) {
                FWPM_CONDITION_IP_LOCAL_PORT
            } else {
                FWPM_CONDITION_IP_REMOTE_PORT
            },
            FWP_MATCH_EQUAL,
            FWP_CONDITION_VALUE0 {
                r#type: FWP_UINT16,
                Anonymous: FWP_CONDITION_VALUE0_0 { uint16: port },
            },
        ),
        // WFP는 IPv4 주소를 호스트 바이트 순서의 u32로 받는다.
        Condition::RemoteAddress(address) => (
            FWPM_CONDITION_IP_REMOTE_ADDRESS,
            FWP_MATCH_EQUAL,
            FWP_CONDITION_VALUE0 {
                r#type: FWP_UINT32,
                Anonymous: FWP_CONDITION_VALUE0_0 {
                    uint32: u32::from(address),
                },
            },
        ),
        Condition::RemoteNetworkV6(address, prefix) => {
            values.networks.push(Box::new(FWP_V6_ADDR_AND_MASK {
                addr: address.octets(),
                prefixLength: prefix,
            }));
            let network: &mut FWP_V6_ADDR_AND_MASK =
                values.networks.last_mut().expect("방금 넣었음");
            (
                FWPM_CONDITION_IP_REMOTE_ADDRESS,
                FWP_MATCH_EQUAL,
                FWP_CONDITION_VALUE0 {
                    r#type: FWP_V6_ADDR_MASK,
                    Anonymous: FWP_CONDITION_VALUE0_0 {
                        v6AddrMask: network,
                    },
                },
            )
        }
        Condition::LocalInterface(luid) => {
            values.luids.push(Box::new(luid));
            let luid: &mut u64 = values.luids.last_mut().expect("방금 넣었음");
            (
                FWPM_CONDITION_IP_LOCAL_INTERFACE,
                FWP_MATCH_EQUAL,
                FWP_CONDITION_VALUE0 {
                    r#type: FWP_UINT64,
                    Anonymous: FWP_CONDITION_VALUE0_0 { uint64: luid },
                },
            )
        }
        Condition::OwnApplication => (
            FWPM_CONDITION_ALE_APP_ID,
            FWP_MATCH_EQUAL,
            FWP_CONDITION_VALUE0 {
                r#type: FWP_BYTE_BLOB_TYPE,
                Anonymous: FWP_CONDITION_VALUE0_0 { byteBlob: app_id.0 },
            },
        ),
    };
    FWPM_FILTER_CONDITION0 {
        fieldKey: field_key,
        matchType: match_type,
        conditionValue: value,
    }
}

/// `lifetime`은 FWPM_FILTER_FLAG_PERSISTENT, FWPM_FILTER_FLAG_BOOTTIME, 또는 세션을 따르는 FWPM_FILTER_FLAG_NONE.
/// 앞의 둘은 한 필터에 함께 줄 수 없다.
fn add_filter(
    engine: &Engine,
    index: usize,
    rule: &Rule,
    lifetime: u32,
    app_id: &AppId,
) -> Result<(), String> {
    let mut provider = PROVIDER;
    let mut name = wide(rule.name);
    let mut values = ConditionValues::default();
    let mut conditions: Vec<FWPM_FILTER_CONDITION0> = rule
        .conditions
        .iter()
        .map(|&item| condition(item, app_id, &mut values))
        .collect();
    let filter = FWPM_FILTER0 {
        filterKey: filter_key(index),
        displayData: FWPM_DISPLAY_DATA0 {
            name: name.as_mut_ptr(),
            description: null_mut(),
        },
        flags: lifetime,
        providerKey: &mut provider,
        providerData: unsafe { zeroed() },
        layerKey: layer_key(rule.layer),
        subLayerKey: SUBLAYER,
        weight: FWP_VALUE0 {
            r#type: FWP_UINT8,
            Anonymous: FWP_VALUE0_0 { uint8: rule.weight },
        },
        numFilterConditions: conditions.len() as u32,
        filterCondition: if conditions.is_empty() {
            null_mut()
        } else {
            conditions.as_mut_ptr()
        },
        action: FWPM_ACTION0 {
            r#type: if rule.permit {
                FWP_ACTION_PERMIT
            } else {
                FWP_ACTION_BLOCK
            },
            Anonymous: unsafe { zeroed() },
        },
        Anonymous: FWPM_FILTER0_0 { rawContext: 0 },
        reserved: null_mut(),
        filterId: 0,
        effectiveWeight: unsafe { zeroed() },
    };
    check(rule.name, unsafe {
        FwpmFilterAdd0(engine.0, &filter, null_mut(), null_mut())
    })
}

fn add_provider_and_sublayer(engine: &Engine) -> Result<(), String> {
    let mut provider_key = PROVIDER;
    let mut name = wide("HomeVPN");
    let provider = FWPM_PROVIDER0 {
        providerKey: PROVIDER,
        displayData: FWPM_DISPLAY_DATA0 {
            name: name.as_mut_ptr(),
            description: null_mut(),
        },
        flags: FWPM_PROVIDER_FLAG_PERSISTENT,
        providerData: unsafe { zeroed() },
        serviceName: null_mut(),
    };
    check("FwpmProviderAdd0", unsafe {
        FwpmProviderAdd0(engine.0, &provider, null_mut())
    })?;
    let sublayer = FWPM_SUBLAYER0 {
        subLayerKey: SUBLAYER,
        displayData: FWPM_DISPLAY_DATA0 {
            name: name.as_mut_ptr(),
            description: null_mut(),
        },
        flags: FWPM_SUBLAYER_FLAG_PERSISTENT,
        providerKey: &mut provider_key,
        providerData: unsafe { zeroed() },
        weight: u16::MAX,
    };
    check("FwpmSubLayerAdd0", unsafe {
        FwpmSubLayerAdd0(engine.0, &sublayer, null_mut())
    })
}

fn remove_filters(engine: &Engine, keys: Range<usize>) -> Result<(), String> {
    for index in keys {
        let key = filter_key(index);
        check_ignoring_missing(
            "FwpmFilterDeleteByKey0",
            unsafe { FwpmFilterDeleteByKey0(engine.0, &key) },
            FWP_E_FILTER_NOT_FOUND,
        )?;
    }
    Ok(())
}

/// 없는 객체는 건너뛴다. 필터를 먼저 지워야 sublayer와 provider를 지울 수 있다.
fn remove_all(engine: &Engine) -> Result<(), String> {
    remove_filters(engine, 0..MAX_FILTERS)?;
    check_ignoring_missing(
        "FwpmSubLayerDeleteByKey0",
        unsafe { FwpmSubLayerDeleteByKey0(engine.0, &SUBLAYER) },
        FWP_E_SUBLAYER_NOT_FOUND,
    )?;
    check_ignoring_missing(
        "FwpmProviderDeleteByKey0",
        unsafe { FwpmProviderDeleteByKey0(engine.0, &PROVIDER) },
        FWP_E_PROVIDER_NOT_FOUND,
    )
}

/// 이전 차단표를 지우고 새로 거는 것을 한 트랜잭션으로 한다. 반복 적용해도 규칙이 겹치지 않고, 그 사이 차단이 빈틈 없이 유지된다.
/// 디스크에 내려쓰지 못하면 실패한다. 그때도 차단은 걸려 있다.
pub fn apply(rules: &[Rule]) -> Result<(), String> {
    crate::log(&apply_quietly(rules)?);
    Ok(())
}

/// 저장했다는 글을 적지 않고 돌려준다. 다른 프로그램이 계속 지우면 감시가 매초 부르기 때문이다.
pub fn apply_quietly(rules: &[Rule]) -> Result<String, String> {
    let engine = Engine::open()?;
    let app_id = AppId::current()?;
    engine.transaction(|engine| {
        let mut boot_keys = BOOT_KEY_STARTS[0];
        for index in 0..BOOT_RULES {
            if filter_action(engine, BOOT_KEY_STARTS[0] + index)?.is_some() {
                boot_keys = BOOT_KEY_STARTS[1];
            }
        }
        remove_all(engine)?;
        add_provider_and_sublayer(engine)?;
        for (index, rule) in rules.iter().enumerate() {
            add_filter(engine, index, rule, FWPM_FILTER_FLAG_PERSISTENT, &app_id)?;
        }
        for (index, rule) in rules.iter().take(BOOT_RULES).enumerate() {
            add_filter(
                engine,
                boot_keys + index,
                rule,
                FWPM_FILTER_FLAG_BOOTTIME,
                &app_id,
            )?;
        }
        Ok(())
    })?;
    flush().map_err(|error| format!("차단은 걸었지만 디스크에 저장하지 못함: {error}"))
}

/// 터널 어댑터로 나가는 IPv4 허용. 놓으면 세션이 닫히며 지워진다.
/// 다른 프로세스가 차단표를 지우면 이 필터도 함께 지워진다(remove_all). 연결 프로세스를 먼저 끝내는 순서로만 막는다.
pub struct TunnelPermit {
    engine: Engine,
    luid: u64,
}

impl TunnelPermit {
    pub fn add(luid: u64) -> Result<Self, String> {
        let engine = Engine::open_session(FWPM_SESSION_FLAG_DYNAMIC)?;
        let permit = TunnelPermit { engine, luid };
        permit.renew()?;
        Ok(permit)
    }

    /// 차단표를 다시 걸면 함께 지워지므로 같은 세션에 다시 넣는다. 실패해도 세션은 남아 다음에 다시 할 수 있다.
    pub fn renew(&self) -> Result<(), String> {
        let app_id = AppId::current()?;
        self.engine.transaction(|engine| {
            remove_filters(engine, TUNNEL_KEYS)?;
            for (index, rule) in TUNNEL_KEYS.zip(&tunnel_rules(self.luid)) {
                add_filter(engine, index, rule, FWPM_FILTER_FLAG_NONE, &app_id)?;
            }
            Ok(())
        })
    }
}

/// 집 출구의 단계별 허용. 놓으면 세션이 닫히며 지워진다. 차단표를 건 뒤에 연다.
pub struct HomePermits {
    engine: Engine,
    rules: Vec<Rule>,
}

impl HomePermits {
    pub fn open() -> Result<Self, String> {
        Ok(HomePermits {
            engine: Engine::open_session(FWPM_SESSION_FLAG_DYNAMIC)?,
            rules: Vec::new(),
        })
    }

    /// 이전 단계의 허용을 새 허용으로 한 번에 바꾼다. 차단 필터는 건드리지 않는다.
    pub fn replace(&mut self, rules: Vec<Rule>) -> Result<(), String> {
        if rules.len() > HOME_KEYS.len() {
            return Err(format!("단계별 허용이 너무 많음({}개)", rules.len()));
        }
        self.rules = rules;
        self.renew()
    }

    /// 차단표를 다시 걸면 함께 지워지므로 마지막 단계의 허용을 다시 넣는다.
    pub fn renew(&self) -> Result<(), String> {
        let app_id = AppId::current()?;
        self.engine.transaction(|engine| {
            remove_filters(engine, HOME_KEYS)?;
            for (index, rule) in HOME_KEYS.zip(&self.rules) {
                add_filter(engine, index, rule, FWPM_FILTER_FLAG_NONE, &app_id)?;
            }
            Ok(())
        })
    }
}

/// 디스크에 내려쓰지 못해도 차단은 이미 풀렸으므로 성공하고 경고만 남긴다.
pub fn remove() -> Result<(), String> {
    Engine::open()?.transaction(remove_all)?;
    crate::log(&flush().unwrap_or_else(|error| {
        format!(
            "경고: 차단은 풀었지만 디스크에 저장하지 못함({error}). 곧바로 PC가 꺼지면 다시 켰을 때 인터넷이 막혀 있을 수 있음. 그때는 homevpn disconnect나 scripts\\windows-unblock.ps1"
        )
    }));
    Ok(())
}

/// 차단 필터(앞의 BLOCK_RULES개)가 영구용과 부팅용 모두 있고 동작이 차단인지.
/// 확인하지 못하면(관리자 권한 없음, BFE 중지, 잠김) 없다고 하지 않고 실패한다.
pub fn present() -> Result<bool, String> {
    let engine = Engine::open()?;
    all_blocking(|index| filter_action(&engine, index))
}

fn all_blocking(
    action: impl Fn(usize) -> Result<Option<FWP_ACTION_TYPE>, String>,
) -> Result<bool, String> {
    let blocks = |start: usize| -> Result<bool, String> {
        for index in start..start + BLOCK_RULES {
            if action(index)? != Some(FWP_ACTION_BLOCK) {
                return Ok(false);
            }
        }
        Ok(true)
    };
    if !blocks(0)? {
        return Ok(false);
    }
    for start in BOOT_KEY_STARTS {
        if blocks(start)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 앱의 필터가 하나라도 남아 있는지. 차단표가 온전하지 않아도 남은 필터가 통신을 막을 수 있다.
pub fn leftover() -> Result<bool, String> {
    let engine = Engine::open()?;
    any_filter(|index| filter_action(&engine, index))
}

fn any_filter(
    action: impl Fn(usize) -> Result<Option<FWP_ACTION_TYPE>, String>,
) -> Result<bool, String> {
    for index in 0..MAX_FILTERS {
        if action(index)?.is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 필터의 동작. 없으면 None.
fn filter_action(engine: &Engine, index: usize) -> Result<Option<FWP_ACTION_TYPE>, String> {
    let key = filter_key(index);
    let mut filter: *mut FWPM_FILTER0 = null_mut();
    let code = unsafe { FwpmFilterGetByKey0(engine.0, &key, &mut filter) };
    if code == FWP_E_FILTER_NOT_FOUND as u32 {
        return Ok(None);
    }
    check("FwpmFilterGetByKey0", code)?;
    let action = unsafe { (*filter).action.r#type };
    unsafe { FwpmFreeMemory0(&mut filter as *mut _ as *mut *mut c_void) };
    Ok(Some(action))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 차단과 허용이 함께 엉뚱한 계층으로 가면 연결도 되고 필터 수도 맞아 알아챌 수 없다. 값은 fwpmu.h의 것이다.
    #[test]
    fn tcp_packets_are_blocked_where_they_leave() {
        let start = |layer| layer_key(layer).data1;
        assert_eq!(start(Layer::TransportV4), 0x09e6_1aea);
        assert_eq!(start(Layer::TransportV6), 0xe173_5bde);
    }

    #[test]
    fn unreadable_filters_are_not_reported_as_absent() {
        let block = Ok(Some(FWP_ACTION_BLOCK));
        assert_eq!(all_blocking(|_| block.clone()), Ok(true));
        assert_eq!(all_blocking(|_| Ok(None)), Ok(false));
        assert!(all_blocking(|_| Err("잠김".into())).is_err());
        // 영구 필터는 있지만 부팅용을 읽지 못한 경우
        let boot_unreadable = |index: usize| match index {
            0..BLOCK_RULES => block.clone(),
            _ => Err("잠김".into()),
        };
        assert!(all_blocking(boot_unreadable).is_err());
        assert!(any_filter(|_| Err("잠김".into())).is_err());
    }

    #[test]
    fn partial_killswitch_is_left_over_but_not_protection() {
        let only_persistent = |index: usize| Ok((index < BLOCK_RULES).then_some(FWP_ACTION_BLOCK));
        assert_eq!(all_blocking(only_persistent), Ok(false));
        assert_eq!(any_filter(only_persistent), Ok(true));
        assert_eq!(any_filter(|_| Ok(None)), Ok(false));
    }

    fn text(guid: GUID) -> String {
        format!(
            "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{}",
            guid.data1,
            guid.data2,
            guid.data3,
            guid.data4[0],
            guid.data4[1],
            guid.data4[2..]
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        )
    }

    #[test]
    fn filter_keys_are_distinct_and_share_base() {
        assert_eq!(text(filter_key(0)), "020139e2-3929-4d04-8da8-dbe574433c00");
        assert_eq!(
            text(filter_key(MAX_FILTERS - 1)),
            "020139e2-3929-4d04-8da8-dbe574433c3f"
        );
    }

    #[test]
    fn waiting_stops_at_the_limit() {
        assert_eq!(within(Duration::from_secs(5), || 7), Ok(7));
        let slow = || std::thread::sleep(Duration::from_secs(5));
        let started = Instant::now();
        assert!(within(Duration::from_millis(50), slow).is_err());
        assert!(started.elapsed() < Duration::from_secs(4));
    }

    #[test]
    fn a_missing_store_is_an_error() {
        let error = flush_key(r"SOFTWARE\homevpn-no-such-key").unwrap_err();
        assert!(error.contains("RegOpenKeyExW"), "{error}");
    }

    /// 앱 없이 쓰는 복구 스크립트가 같은 키를 지워야 한다.
    #[test]
    fn unblock_script_uses_same_keys() {
        let script = include_str!("../../../../scripts/windows-unblock.ps1");
        assert!(script.contains(&text(PROVIDER)));
        assert!(script.contains(&text(SUBLAYER)));
        assert!(script.contains("020139e2-3929-4d04-8da8-dbe574433c"));
        assert!(script.contains(&format!("$MaxFilters = {MAX_FILTERS}")));
        assert!(script.contains(STORE));
    }
}
