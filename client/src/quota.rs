//! 월 중계 한도. 쓴 양을 파일에 남겨 재시작해도 이어서 센다. 모르면 막는다: 파일이 없거나, 해석되지 않거나, 쓰지 못하거나,
//! 시계가 기록된 달보다 과거면 오류를 내고, 부르는 쪽(relay.rs)이 중계를 닫는다.
//!
//! 한 단위를 먼저 쓴 것으로 기록(fsync)하고 그만큼 쓴다. 강제 종료돼도 적게 세지 않고, 재시작마다 최대 한 단위를 더 센다.
//! 파일: {"month": "2026-12"(UTC), "used": 바이트, "exhausted": 참/거짓, "limit": 바이트}. 제어 서버도 읽는다.

use crate::log;
use crate::net;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// 선기록 단위는 한도의 1/100이다. 기록(fsync)하는 동안 받기가 멈추므로 드물게 한다. 100GB면 1GB, 50Mbit/s에서 약 80초마다다.
const UNITS: u64 = 100;
const WARNING_PERCENTS: [u64; 3] = [50, 80, 95];
/// 그룹(제어 서버)이 소진 여부를 읽는다. 비밀은 들어 있지 않다.
const FILE_MODE: u32 = 0o640;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
struct Record {
    month: String,
    used: u64,
    exhausted: bool,
    /// 제어 서버가 사용률을 알리는 데만 쓴다. 판정은 늘 지금 설정의 한도로 한다.
    #[serde(default)]
    limit: u64,
}

#[derive(Debug)]
pub struct Quota {
    path: PathBuf,
    limit: u64,
    /// 실제로 쓴 양. 파일의 used는 늘 이 값 이상이다.
    used: u64,
    recorded: Record,
    warned: usize,
}

/// 1970-01-01부터의 초를 UTC의 "연-월"로 바꾼다. 문자열 순서가 시간 순서와 같다.
fn month_of(unix: u64) -> String {
    let mut days = unix / 86400;
    let mut year = 1970;
    let leap = |year: u64| {
        year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400))
    };
    while days >= 365 + u64::from(leap(year)) {
        days -= 365 + u64::from(leap(year));
        year += 1;
    }
    let february = 28 + u64::from(leap(year));
    let mut month = 1;
    for length in [31, february, 31, 30, 31, 30, 31, 31, 30, 31, 30] {
        if days < length {
            break;
        }
        days -= length;
        month += 1;
    }
    format!("{year:04}-{month:02}")
}

fn is_month(text: &str) -> bool {
    text.len() == 7
        && text.bytes().enumerate().all(|(index, byte)| match index {
            4 => byte == b'-',
            _ => byte.is_ascii_digit(),
        })
}

fn write(path: &Path, record: &Record) -> Result<(), String> {
    let directory = path.parent().unwrap_or(Path::new("."));
    let text = serde_json::to_string(record).expect("사용량은 항상 JSON으로 바뀜");
    net::write_durable(directory, path, &text, FILE_MODE)
        .map_err(|error| format!("사용량 파일 쓰기 실패: {error}"))
}

/// 처음 설치할 때 한 번만 부른다. 있는 파일은 덮지 않는다(지우면 이번 달에 쓴 양을 잊는다).
pub fn create(path: &Path, now: u64) -> Result<(), String> {
    if path.exists() {
        return Err(format!("이미 있음: {}", path.display()));
    }
    let month = month_of(now);
    write(
        path,
        &Record {
            month,
            used: 0,
            exhausted: false,
            limit: 0,
        },
    )
}

impl Quota {
    pub fn open(path: &Path, limit: u64, now: u64) -> Result<Self, String> {
        let text =
            fs::read_to_string(path).map_err(|error| format!("사용량 파일 읽기 실패: {error}"))?;
        let recorded: Record = serde_json::from_str(&text)
            .map_err(|error| format!("사용량 파일 해석 실패: {error}"))?;
        if !is_month(&recorded.month) {
            return Err("사용량 파일 해석 실패: 달 형식이 다름".into());
        }
        let mut quota = Self {
            path: path.into(),
            limit,
            used: recorded.used,
            recorded,
            warned: 0,
        };
        if !quota.start_month(now)? {
            // 한도가 바뀌었을 수 있다. 쓸 수 있는지도 여기서 확인한다.
            quota.record(quota.used)?;
        }
        quota.warn();
        Ok(quota)
    }

    /// 달이 바뀌었으면 0부터 다시 센다. 참이면 바뀐 것이다.
    pub fn start_month(&mut self, now: u64) -> Result<bool, String> {
        let month = month_of(now);
        if month < self.recorded.month {
            return Err(format!(
                "시계가 기록된 달({})보다 과거({month})",
                self.recorded.month
            ));
        }
        if month == self.recorded.month {
            return Ok(false);
        }
        let fresh = Record {
            month,
            used: 0,
            exhausted: self.limit == 0,
            limit: self.limit,
        };
        write(&self.path, &fresh)?;
        self.recorded = fresh;
        self.used = 0;
        self.warned = 0;
        Ok(true)
    }

    pub fn exhausted(&self) -> bool {
        self.recorded.exhausted
    }

    pub fn used(&self) -> u64 {
        self.used
    }

    /// 이미 받은 것. 막을 수 없으므로 세기만 하고, 한도에 닿으면 소진으로 바꾼다.
    /// 기록에 실패하면 이 데이터그램 하나는 세지 못한다. 부르는 쪽이 중계를 닫으므로 더 늘지 않는다.
    pub fn received(&mut self, bytes: u64) -> Result<(), String> {
        self.reserve(bytes)?;
        self.used += bytes;
        self.warn();
        Ok(())
    }

    /// 보내기 전에 부른다. 보내면 한도를 넘게 되면 거짓이고 소진으로 바꾼다.
    pub fn may_send(&mut self, bytes: u64) -> Result<bool, String> {
        if self.exhausted() {
            return Ok(false);
        }
        if self.used + bytes > self.limit {
            self.record(self.limit.max(self.used))?;
            return Ok(false);
        }
        self.reserve(bytes)?;
        self.used += bytes;
        self.warn();
        Ok(true)
    }

    fn reserve(&mut self, bytes: u64) -> Result<(), String> {
        let needed = self.used + bytes;
        if needed <= self.recorded.used && (needed < self.limit || self.exhausted()) {
            return Ok(());
        }
        let unit = self.limit / UNITS;
        self.record_with(needed.max((self.used + unit).min(self.limit)), needed)
    }

    fn record(&mut self, used: u64) -> Result<(), String> {
        self.record_with(used, used)
    }

    /// 기록할 양(선기록 포함)과 소진 판정에 쓸 실제 양.
    fn record_with(&mut self, recorded: u64, actual: u64) -> Result<(), String> {
        let next = Record {
            month: self.recorded.month.clone(),
            used: recorded,
            exhausted: actual >= self.limit,
            limit: self.limit,
        };
        write(&self.path, &next)?;
        if next.exhausted && !self.recorded.exhausted {
            log("relay: 이번 달 중계 한도를 다 씀");
        }
        self.recorded = next;
        Ok(())
    }

    /// 정상 종료. 선기록을 실제로 쓴 양으로 줄인다. 실패하면 큰 값이 남는다.
    pub fn close(mut self) -> Result<(), String> {
        if self.exhausted() {
            return Ok(());
        }
        self.record(self.used)
    }

    fn warn(&mut self) {
        while let Some(percent) = WARNING_PERCENTS.get(self.warned) {
            if u128::from(self.used) * 100 < u128::from(self.limit) * u128::from(*percent) {
                return;
            }
            log(&format!("relay: 이번 달 중계 한도의 {percent}%를 씀"));
            self.warned += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DECEMBER: u64 = 1_798_000_000; // 2026-12-23
    const JANUARY: u64 = 1_798_761_600; // 2027-01-01 00:00:00 UTC

    struct File(PathBuf);
    impl File {
        fn new(name: &str) -> Self {
            let directory =
                std::env::temp_dir().join(format!("homevpn-quota-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&directory);
            fs::create_dir(&directory).unwrap();
            let file = Self(directory.join("usage.json"));
            create(&file.0, DECEMBER).unwrap();
            file
        }
        fn recorded(&self) -> Record {
            serde_json::from_str(&fs::read_to_string(&self.0).unwrap()).unwrap()
        }
        fn open(&self, limit: u64) -> Quota {
            Quota::open(&self.0, limit, DECEMBER).unwrap()
        }
    }
    impl Drop for File {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(self.0.parent().unwrap());
        }
    }

    #[test]
    fn months_in_utc() {
        for (unix, month) in [
            (0, "1970-01"),
            (951_782_399, "2000-02"),   // 2000-02-28 23:59:59
            (951_868_800, "2000-03"),   // 2000-03-01
            (1_709_164_800, "2024-02"), // 2024-02-29
            (1_709_251_200, "2024-03"),
            (JANUARY - 1, "2026-12"),
            (JANUARY, "2027-01"),
        ] {
            assert_eq!(month_of(unix), month, "{unix}");
        }
    }

    #[test]
    fn never_sends_past_the_limit_for_any_limit() {
        let file = File::new("limits");
        for limit in [0, 1, 99, 1500, 1501, 150_000, 1_000_000] {
            fs::remove_file(&file.0).unwrap();
            create(&file.0, DECEMBER).unwrap();
            let mut quota = file.open(limit);
            let mut sent = 0;
            while quota.may_send(1500).unwrap() {
                sent += 1500;
                assert!(file.recorded().used >= sent, "적게 기록함");
                assert!(file.recorded().used <= limit);
            }
            assert_eq!(sent, limit / 1500 * 1500);
            assert!(file.recorded().exhausted && !quota.may_send(1).unwrap());
            drop(quota);
            assert!(file.open(limit).exhausted(), "재시작 뒤에도 소진");
            assert!(
                !file.open(limit * 2 + 3000).exhausted(),
                "한도를 올리면 풀림"
            );
            assert!(!file.recorded().exhausted);
        }
    }

    #[test]
    fn killed_process_overcounts_by_at_most_one_unit() {
        let file = File::new("killed");
        let (limit, unit) = (1_000_000, 10_000);
        let mut actual = 0;
        for restart in 1..=20 {
            let mut quota = file.open(limit); // drop은 기록하지 않으므로 강제 종료와 같다
            for _ in 0..3 {
                assert!(quota.may_send(1000).unwrap());
                quota.received(500).unwrap();
                actual += 1500;
            }
            let recorded = file.recorded().used;
            assert!(recorded >= actual && recorded <= actual + restart * unit);
        }
        let before = file.recorded().used;
        let mut quota = file.open(limit);
        assert!(quota.may_send(700).unwrap());
        quota.close().unwrap();
        assert_eq!(file.recorded().used, before + 700, "정상 종료면 실제 쓴 양");
    }

    #[test]
    fn received_data_can_exhaust_the_limit() {
        let file = File::new("received");
        let mut quota = file.open(1000);
        quota.received(999).unwrap();
        assert!(!quota.exhausted());
        quota.received(1).unwrap();
        assert!(quota.exhausted() && file.recorded().exhausted);
        quota.received(50).unwrap();
        assert_eq!(file.recorded().used, 1050);
    }

    #[test]
    fn month_change_resets_and_past_clock_is_refused() {
        let file = File::new("month");
        let mut quota = file.open(1000);
        while quota.may_send(100).unwrap() {}
        assert!(!quota.start_month(JANUARY - 1).unwrap());
        assert!(quota.exhausted());
        assert!(quota.start_month(JANUARY).unwrap());
        assert!(quota.may_send(100).unwrap());
        assert_eq!(file.recorded().month, "2027-01");
        assert!(quota.start_month(DECEMBER).is_err());
        assert!(Quota::open(&file.0, 1000, DECEMBER).is_err());
        assert_eq!(
            file.recorded().month,
            "2027-01",
            "거부하면서 기록을 바꾸지 않음"
        );
    }

    #[test]
    fn unknown_usage_is_an_error() {
        let file = File::new("broken");
        assert!(create(&file.0, DECEMBER).is_err(), "있는 파일은 덮지 않음");
        for text in [
            "",
            "{}",
            "[]",
            r#"{"month": "2026-12", "used": -1, "exhausted": false}"#,
            r#"{"month": "", "used": 5, "exhausted": true}"#,
            r#"{"month": "2026/11", "used": 5, "exhausted": true}"#,
        ] {
            fs::write(&file.0, text).unwrap();
            assert!(Quota::open(&file.0, 1000, DECEMBER).is_err(), "{text}");
        }
        fs::remove_file(&file.0).unwrap();
        assert!(Quota::open(&file.0, 1000, DECEMBER).is_err());
        assert!(!file.0.exists(), "없는 파일을 스스로 만들지 않음");
    }

    #[test]
    fn failed_write_is_an_error_and_keeps_the_larger_value() {
        let file = File::new("unwritable");
        let mut quota = file.open(1_000_000);
        assert!(quota.may_send(1000).unwrap());
        // 임시 파일 자리를 디렉터리로 막으면 root로 돌려도 쓰기가 실패한다.
        fs::create_dir(file.0.with_extension("tmp")).unwrap();
        assert!(quota.may_send(9000).unwrap(), "이미 기록한 단위 안");
        assert!(quota.may_send(1).is_err());
        assert!(quota.close().is_err());
        assert_eq!(file.recorded().used, 10_000);
    }
}
