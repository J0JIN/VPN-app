//! 집 출구의 연결 프로세스 하나를 pid 파일의 잠금으로 구별하고 끝낸다.

use crate::config::Config;
use std::fs::{self, File};
use std::io::{Read, Seek, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// disconnect가 연결 프로세스의 종료를 기다리는 시간. 넘으면 SIGKILL한다.
const STOP_WAIT: Duration = Duration::from_secs(5);

pub fn pid_path(config: &Config) -> PathBuf {
    config.state_dir.join("connect.pid")
}

/// 연결 프로세스는 pid 파일에 배타 잠금을 쥔 채 돈다. 잠금은 프로세스가 끝나면 커널이 푼다.
/// 그래서 pid 번호 재사용이나 실행 파일 교체(업그레이드)와 상관없이 살아 있는지 알 수 있다.
fn try_lock(file: &File) -> bool {
    lock_command(file, libc::F_OFD_SETLK).is_ok()
}

/// 다른 프로세스가 잠금을 쥐고 있는지 본다. 묻기만 하고 쥐지 않으므로, 그 순간에 시작한 connect가 거부되지 않는다.
/// 조회가 실패하면 쥐고 있는 것으로 본다.
fn is_locked(file: &File) -> bool {
    !matches!(lock_command(file, libc::F_OFD_GETLK), Ok(libc::F_UNLCK))
}

/// 파일 전체의 배타 잠금에 대한 fcntl 명령. 커널이 채운 l_type을 돌려준다.
fn lock_command(file: &File, command: libc::c_int) -> std::io::Result<libc::c_int> {
    // SAFETY: flock은 정수뿐인 C 구조체라 0이 유효하다. OFD 명령은 l_pid가 0이어야 한다.
    let mut lock: libc::flock = unsafe { std::mem::zeroed() };
    lock.l_type = libc::F_WRLCK as libc::c_short;
    lock.l_whence = libc::SEEK_SET as libc::c_short;
    // SAFETY: fd는 file이 가진 열린 파일이고, lock은 호출 동안 살아 있다.
    if unsafe { libc::fcntl(file.as_raw_fd(), command, &mut lock) } == -1 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(lock.l_type.into())
}

/// 살아 있는 연결 프로세스(pid 파일의 잠금을 쥔 프로세스)의 pid.
pub fn running_pid(config: &Config) -> Option<u32> {
    let mut file = File::open(pid_path(config)).ok()?;
    if !is_locked(&file) {
        return None;
    }
    let mut text = String::new();
    file.read_to_string(&mut text).ok()?;
    text.trim().parse().ok()
}

/// pid 파일을 만들고 잠근다. 돌려준 파일을 연결 프로세스가 끝날 때까지 쥐고 있어야 한다.
pub fn hold(config: &Config) -> Result<File, String> {
    let path = pid_path(config);
    let mut file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(&path)
        .map_err(|error| format!("{} 열기 실패: {error}", path.display()))?;
    if !try_lock(&file) {
        return Err("다른 연결 프로세스가 있음. 먼저 homevpn disconnect".into());
    }
    file.set_len(0)
        .and_then(|()| file.rewind())
        .and_then(|()| write!(file, "{}", std::process::id()))
        .map_err(|error| format!("{} 쓰기 실패: {error}", path.display()))?;
    Ok(file)
}

/// 연결 프로세스를 끝내고 끝날 때까지 기다린다. 기다리지 않으면 그 프로세스가 정리 뒤에 상태 파일을 다시 쓸 수 있다.
pub fn stop(config: &Config) -> Result<(), String> {
    if let Some(pid) = running_pid(config) {
        let signal = |number| {
            // SAFETY: kill은 메모리를 건드리지 않는다. pid는 잠금을 쥔 연결 프로세스다.
            unsafe { libc::kill(pid as libc::pid_t, number) };
        };
        let running = || running_pid(config).is_some();
        signal(libc::SIGTERM);
        let deadline = Instant::now() + STOP_WAIT;
        while running() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        if running() {
            crate::log(&format!("연결 프로세스({pid})가 끝나지 않아 강제 종료"));
            signal(libc::SIGKILL);
            while running() {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
    match fs::remove_file(pid_path(config)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("{} 삭제 실패: {error}", pid_path(config).display()))
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn status_does_not_block_connect_but_a_running_connection_does() {
        let state_dir =
            std::env::temp_dir().join(format!("homevpn-pid-lock-{}", std::process::id()));
        fs::create_dir_all(&state_dir).unwrap();
        let config = Config {
            private_key_file: PathBuf::new(),
            state_dir: state_dir.clone(),
            connect_timeout_seconds: 1,
            exits: Default::default(),
            homes: Default::default(),
        };
        drop(hold(&config).unwrap());
        let finished = AtomicBool::new(false);
        let refused = std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    while !finished.load(Ordering::Relaxed) {
                        running_pid(&config);
                    }
                });
            }
            let refused = (0..5000).filter(|_| hold(&config).is_err()).count();
            finished.store(true, Ordering::Relaxed);
            refused
        });
        assert_eq!(refused, 0, "status를 부르는 동안 connect가 거부됨");

        let held = hold(&config).unwrap();
        assert_eq!(running_pid(&config), Some(std::process::id()));
        assert!(hold(&config).is_err());
        // 연결 프로세스가 띄운 자식이 더 오래 살아도 잠금은 남지 않는다.
        let mut child = std::process::Command::new("sleep")
            .arg("10")
            .spawn()
            .unwrap();
        drop(held);
        // 자식은 exec한 뒤에 fd를 닫으므로 잠깐 기다릴 수 있다. 자식은 그보다 오래 산다.
        let released = (0..100).any(|_| {
            std::thread::sleep(Duration::from_millis(10));
            running_pid(&config).is_none()
        });
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(released, "자식 프로세스가 잠금을 쥔 채 남음");
        fs::remove_file(pid_path(&config)).unwrap();
        fs::remove_dir(&state_dir).unwrap();
    }
}
