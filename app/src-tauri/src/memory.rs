//! 서비스가 알려 주지 않아 앱이 켜져 있는 동안 본 것으로 기억하는 값. 앱을 다시 켜면 모른다.

use crate::service::{ActiveState, Exit, Health, Kind};
use crate::view::{key, Config, Observed, Reach, Vpn};

/// 서비스가 비정상 종료하면 Windows가 약 1초 뒤 다시 띄운다. 그보다 길게 기다린 뒤에 멈춤이나 응답 없음으로 판정한다.
/// 실제 서비스에서 재 보고 정한다(명세 14장).
const REACH_GRACE_SECONDS: u64 = 3;
/// 서비스가 떠 있는데 이 시간이 지나도 답이 없으면 응답 없음으로 판정한다.
const HUNG_AFTER_SECONDS: u64 = 10;
/// 누른 명령. 서비스가 알리는 상태가 바뀌거나 명령의 답이 올 때까지 남는다(명세 15.4절).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Busy {
    pub act: String,
    pub argument: Option<String>,
    /// 연결 취소와 해제. 누른 뒤에는 화면이 "보호 중"이나 "막힘"을 말하지 않아야 한다.
    pub release: bool,
    pub since: u64,
    pressed_on: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Leaving {
    /// 차단이 걸린 연결 중에 눌렀으면 취소, 그 밖이면 해제.
    pub cancel: bool,
    /// 누르기 직전에 차단이 없었다.
    pub open: bool,
    pub since: u64,
    /// 서비스가 연결을 시작하는 중(pending: connect)에 눌렀다. 서비스는 시작을 마친 뒤에야 해제를 시작한다.
    pub waited_start: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    Connect,
    /// 서비스가 설정을 이유로 연결을 거부했다.
    ConnectConfig,
    /// 어느 출구인지 모르는 채 연결이 눌렸다.
    ConnectNoExit,
    /// "해제 후 다시 연결"에서 해제 뒤의 연결을 보내지 않고 버렸다.
    Reconnect,
    /// "해제 후 다시 연결"의 연결을 보냈지만 서비스가 거부했다.
    ReconnectRefused,
    Release,
    Cancel,
    /// 해제나 취소(참이면 취소)가 실패로 답했는데 꺼졌고 차단도 없다. 해제는 된 것이다(디자인 잠정안 3.12).
    Untidy(bool),
    /// 받아들여진 연결이 연결 중도 보이지 않은 채 꺼짐으로 돌아왔다. 서비스의 문장은 없다.
    ConnectStopped,
    /// 받아들여진 연결이 연결 중도 보이지 않은 채 차단됨에 머문다. 이 차단됨이 끝난 시도의 것인지
    /// 앞 연결의 것인지 서비스의 답으로는 가르지 못한다(디자인 3.15). 출구를 모르는 차단됨과
    /// 설정을 읽지 못한 막힌 꺼짐도 같다(디자인 3.17).
    ConnectNotYet,
    Start,
    /// 서비스가 "사용 안 함"으로 설정돼 시작되지 않았다.
    StartDisabled,
    /// 서비스가 다른 연결이나 해제를 처리하는 중이라 거부했다.
    Busy,
    /// 서비스가 VPN을 안전하게 끌 수 없어 멈췄다(driver_not_held). 손 복구를 권하지 않는다.
    NotHeld(Stopped),
    /// 서비스가 차단이 걸려 있는지 확인하지 못해 멈췄다(block_not_confirmed). 막혔다고 말할 수 없다.
    NotConfirmed(Stopped),
}

/// driver_not_held나 block_not_confirmed로 멈춘 명령.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stopped {
    Release,
    Cancel,
    /// "해제 후 다시 연결"의 해제. 연결은 보내지 않았다.
    ReleaseThenConnect,
    Connect,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub kind: FailureKind,
    pub detail: String,
    pub lost: Option<Lost>,
}

/// 서비스의 답 없이 끝난 명령(명세 15.12절).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lost {
    /// 보내지 못했다. 명령은 나가지 않았다.
    Unsent,
    /// 보냈는데 답을 받지 못했다. 됐는지 알 수 없다.
    Unanswered,
}

/// 알림을 고르는 데 쓰는 기억(명세 15.7절).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unresolved {
    /// 확인 불가의 알림만 나갔다. 연결은 끊긴 적이 없을 수 있다.
    UnknownOnly,
    Other,
}

#[derive(Debug, Default)]
pub struct Told {
    /// 마지막으로 알려진 상태. 확인 불가는 여기에 들지 않는다(꺼짐 → 확인 불가 → 꺼짐은 바뀐 것이 아니다).
    pub stage: Option<&'static str>,
    /// 해제하는 중이 되기 전의 상태. 꺼짐이 됐을 때 무엇이 꺼졌는지 가른다.
    pub before_leaving: Option<&'static str>,
    /// 이어지는 확인 불가를 이미 알렸다.
    pub unknown: bool,
    pub recovering_at: Option<u64>,
    /// 나쁜 소식의 알림이 실제로 나갔고 아직 풀리지 않았다. 이때의 연결됨만 알린다(명세 15.7절).
    pub unresolved: Option<Unresolved>,
    /// 이 앱이 보낸 해제·취소가 진행 중이다. 기다리던 대로 끝나면 알리지 않는다.
    pub own_release: bool,
    /// 설정 파일을 읽지 못하고 차단만 확인된 상태가 이어지기 시작한 때.
    pub unconfigured_since: Option<u64>,
    /// "해제 후 다시 연결"에서 해제 뒤에 보낸 연결이 거부돼 꺼진 채 남았다. 한 번 알린다.
    pub reconnect_refused: bool,
    /// 받아들여진 연결이 말없이 꺼짐으로 돌아왔다. 한 번 알린다.
    pub connect_stopped: bool,
    /// 받아들여진 연결이 연결 중을 보이지 않고 차단됨에 머문다. 한 번 알린다.
    pub connect_not_yet: bool,
    /// 이 앱이 보낸 명령의 실패 상자가 떴고 아직 알리지 않았다.
    pub failure_untold: bool,
}

/// 받아들여진 연결의 답 뒤에 본 것.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Accepted {
    /// 서비스가 받아들였다고 답한 때.
    since: u64,
    /// 서비스에 닿지 않은 조회가 있었다. 그 사이 서비스가 다시 시작했으면 앞 연결의 차단됨이 그대로 온다.
    unreached: bool,
    /// 차단이 있고 복구를 기다리지 않는 차단됨을 처음 받은 때.
    blocked_since: Option<u64>,
    /// 누른 때나 그 뒤에 차단됨을 봤다. 서비스는 스스로 차단을 풀지 않으니 그 뒤의 꺼짐은 다른 곳의 해제다.
    blocked: bool,
}

/// 받아들여진 연결 뒤의 차단됨을 이만큼 지난 조회에서 한 번 더 받아야 말한다.
/// 서비스는 0.5초 안에 다시 물으면 앞의 답을 되풀이한다. 초 단위의 시계로 그보다 길게 잡는다.
const ACCEPTED_BLOCKED_SECONDS: u64 = 2;
/// 받아들여진 연결이 어찌 됐는지 이만큼 지나도 가르지 못하면 그만둔다. 서비스는 새 연결이 첫 상태를 쓰기까지
/// 길어야 30초 동안 앞 연결의 상태를 가린다. 그보다 늦은 꺼짐이나 차단됨은 이 연결의 것이라고 말할 수 없다.
/// 서비스의 30초에 조회 간격과 답이 오가는 시간의 여유 10초를 더했다. 서비스가 시작하는 중이라고 답하는
/// 동안은 세지 않고, 그 답이 끝난 때부터 센다.
const ACCEPTED_WAIT_SECONDS: u64 = 40;

/// 차단이 있든 없든 서비스가 차단됨이라고 답했다.
pub fn blocked_state(observed: &Observed) -> bool {
    matches!(observed, Observed::Active(active) if active.state == ActiveState::Blocked)
}

impl Accepted {
    pub fn at(since: u64, blocked: bool) -> Self {
        Self {
            since,
            blocked,
            ..Self::default()
        }
    }
}

#[derive(Debug, Default)]
pub struct Memory {
    pub exits: Vec<Exit>,
    pub last_exit: Option<String>,
    /// 지금의 연결 시도가 꺼짐에서 시작했다.
    pub from_off: bool,
    pub leaving: Option<Leaving>,
    pub failure: Option<Failure>,
    pub busy: Option<Busy>,
    /// 서비스가 연결을 막 받았고 차단이 걸렸는지는 아직 모른다(pending: connect).
    /// 이 앱이 눌렀든 다른 창이나 명령줄이 시작했든 같다.
    pub starting: bool,
    /// 이 앱이 보낸 연결을 서비스가 받아들였고, 그 연결이 어찌 됐는지 가를 상태를 아직 보지 못했다.
    /// 다음에 보내는 명령(취소 포함)에 지운다.
    pub accepted: Option<Accepted>,
    /// 이번 조회에 서비스가 답하지 않았다. 본 것 없이 연결을 시작하는 중이면 화면은 "확인하는 중"이어도 답한 것이다.
    /// observe가 넣는다.
    pub unanswered: bool,
    /// 그것을 처음 본 때. 오래 이어지면 취소 버튼을 보인다.
    pub starting_since: Option<u64>,
    pub told: Told,
    pub firewall_note: bool,
    /// Windows 시작 시 실행에 등록돼 있다(레지스트리에서 읽은 값).
    pub autostart: bool,
    /// 방금 누른 스위치가 바란 대로 바뀌지 않았다. 값은 바라던 쪽(켜기면 참).
    pub autostart_failed: Option<bool>,
    /// 앱과 같은 폴더에 사용 설명서 파일이 있다.
    pub guide: bool,
    /// 마지막으로 누른 "사용 설명서 열기"가 실패했다. 다음 조작("시작 시 실행"은 빼고)이나 서비스 상태가 바뀔 때 지운다.
    pub guide_failed: bool,
    // ponytail: 메모리에만 둔다. 앱을 다시 켜면 집 첫 연결 안내가 다시 나온다. 저장할 곳이 정해지면 옮긴다.
    pub home_connected: bool,
    /// 직전에 답을 받은 조회가 새 연결의 앞(꺼짐, 연결하는 중, 연결을 시작하는 중)이었는지.
    /// 답을 받지 못한 조회는 건너뛴다.
    pub before_connect: bool,
    /// 서비스가 설정 파일을 읽지 못했을 때 알린 문장. 막힌 꺼짐 화면의 "자세히"에 쓴다.
    pub config_error: Option<String>,
    /// 서비스가 알려 준 연결 제한 시간. "최대 N초"와 "끝나지 않음" 판정에 쓴다.
    pub connect_timeout_seconds: Option<u64>,
    /// 서비스가 답하지 않기 시작한 때와 그때의 서비스 상태. 상태가 바뀌면(멈춤에서 시작됨 등) 다시 센다.
    pub unreachable_since: Option<(u64, Health)>,
}

impl Memory {
    pub fn kind(&self, exit: &str) -> Option<Kind> {
        self.exits
            .iter()
            .find(|known| known.name == exit)
            .and_then(|known| known.kind)
    }

    /// 새로 본 것을 반영한다. 화면 값을 만들기 전에 부른다.
    pub fn observe(&mut self, previous: Option<&Observed>, next: &Observed, now: u64) {
        // 응답 없음 안에서 판정만 바뀐 것으로는 실패 상자를 지우지 않는다(명세 15.12절).
        let unanswered = matches!(next, Observed::Unreachable(_)) && !self.starting;
        let judging = self.unanswered && unanswered;
        self.unanswered = unanswered;
        let changed = previous.map(key) != Some(key(next));
        self.guide_failed &= !changed;
        // 버려진 다시 연결의 상자는 차단이 있는 연결 상태를 볼 때까지 남긴다. 사용자는 다시 보호될 것으로 알고 있다.
        let kept = !matches!(next, Observed::Active(active) if active.killswitch_active)
            && matches!(&self.failure, Some(failure) if matches!(failure.kind, FailureKind::Reconnect | FailureKind::ReconnectRefused));
        if changed && !judging && !kept {
            self.failure = None;
        }
        if let Some(kind) = self.accepted_ended(next, now) {
            self.failure = Some(Failure {
                kind,
                detail: String::new(),
                lost: None,
            });
            // "아직 연결되지 않았습니다"의 알림은 차단됨 화면에서만 나간다. 출구를 모르는 차단됨으로 바뀐 때는
            // 그 화면의 알림이 나가고, 막힌 꺼짐에서 설정을 못 읽는 막힌 꺼짐으로 돌아온 때는 알림이 없다.
            match kind {
                FailureKind::ConnectNotYet => self.told.connect_not_yet = true,
                _ => self.told.connect_stopped = true,
            }
        }
        // 서비스가 답하지 않은 조회에서는 해제의 기억(busy, leaving)을 건드리지 않는다. 상태가 바뀐 것이 아니다.
        let unreachable = self.unanswered;
        if !unreachable {
            self.unreachable_since = None;
        }
        // 연결을 시작하는 중에 누른 취소는 서비스가 시작을 마친 뒤에야 받는다. 그 사이의 변화(연결 중이 됨)로는
        // "취소하는 중"을 거두지 않는다. 거두는 것은 해제가 시작됐거나 명령의 답이 온 때다.
        let waiting_start = !matches!(next, Observed::Pending)
            && self.busy.as_ref().is_some_and(|busy| busy.release)
            && self
                .leaving
                .as_ref()
                .is_some_and(|leaving| leaving.waited_start);
        if matches!(&self.busy, Some(busy) if busy.pressed_on != key(next) && !unreachable && !waiting_start)
        {
            self.busy = None;
        }
        let before_connect = self.before_connect;
        self.before_connect = match next {
            _ if self.starting => true,
            Observed::Unreachable(_) => before_connect,
            Observed::Off | Observed::OffBlocked(..) => true,
            Observed::Active(active) => active.state == ActiveState::Connecting,
            _ => false,
        };
        match next {
            Observed::Active(active) => {
                self.last_exit = Some(active.exit.clone());
                // 해제를 보냈는데 서비스가 아직 앞의 상태를 알리는 동안에는 누르기 직전의 기억을 지우지 않는다.
                if !self.busy.as_ref().is_some_and(|busy| busy.release) {
                    self.leaving = None;
                    // 해제를 기다리는 중이 아닌데 연결이 살아 있다. 이 앱의 해제는 되지 않은 것이다
                    // (답 없이 끊긴 해제 뒤에 다른 곳에서 꺼지면 알려야 한다).
                    if matches!(
                        active.state,
                        ActiveState::Connected | ActiveState::Recovering
                    ) {
                        self.told.own_release = false;
                    }
                }
                let home = self.kind(&active.exit) == Some(Kind::Home);
                let previous_state = match previous {
                    Some(Observed::Active(before)) => Some(before.state),
                    _ => None,
                };
                match active.state {
                    ActiveState::Connecting => {
                        self.from_off = match previous {
                            Some(Observed::Off) => true,
                            _ => previous_state == Some(ActiveState::Connecting) && self.from_off,
                        };
                        self.firewall_note = home && !self.home_connected;
                    }
                    // 첫 집 연결의 연결됨에 한 번 켠다. 방금 시작한 연결일 때만이다: 스스로 돌아온 연결이나
                    // 앱을 켰을 때 이미 연결돼 있던 것은 언제 연결됐는지 몰라 켜지 않는다.
                    ActiveState::Connected if home && !self.home_connected => {
                        self.firewall_note = before_connect;
                        self.home_connected = true;
                    }
                    ActiveState::Connected => {
                        // 켜진 안내는 연결됨이 이어지는 동안 남는다.
                        // 판정 전의 응답 없음을 사이에 두고 돌아온 것은 상태가 바뀐 것이 아니다(명세 315행).
                        self.firewall_note &=
                            matches!(
                                previous_state,
                                Some(ActiveState::Connecting | ActiveState::Connected)
                            ) || matches!(previous, Some(Observed::Unreachable(Reach::Checking)));
                    }
                    ActiveState::Recovering | ActiveState::Blocked => self.firewall_note = false,
                }
            }
            Observed::Pending => {
                self.firewall_note = false;
                // 앱을 다시 켜서 누가 무엇을 눌렀는지 모르면 해제로 본다.
                let leaving = self.leaving.get_or_insert(Leaving {
                    cancel: false,
                    open: false,
                    since: now,
                    waited_start: false,
                });
                // 연결을 시작하는 중에 누른 취소는 서비스가 해제를 시작한 때부터 센다(명세 15.4절).
                if std::mem::take(&mut leaving.waited_start) {
                    leaving.since = now;
                }
            }
            Observed::OffBlocked(..)
            | Observed::Exposed
            | Observed::Unconfigured { .. }
            | Observed::Unstated(_) => {
                self.firewall_note = false;
                if !self.busy.as_ref().is_some_and(|busy| busy.release) {
                    self.leaving = None;
                }
            }
            Observed::Off | Observed::NoConfig { .. } | Observed::Unreachable(_) => {
                // 시작도 끝난 꺼짐을 실제로 봤다. 해제하는 중(pending)을 조회가 놓쳤어도 맡긴 취소는 끝난 것이다.
                let settled = !unreachable && !self.starting;
                if settled && self.busy.as_ref().is_some_and(|busy| busy.release) {
                    self.busy = None;
                }
                if !unreachable && (settled || !waiting_start) {
                    self.leaving = None;
                }
                // 답을 받지 못한 조회로는 안내를 지우지 않는다. 돌아온 연결됨에서 판정 전이었는지로 가른다.
                self.firewall_note &= matches!(next, Observed::Unreachable(_));
            }
        }
    }

    /// 받아들여진 연결이 연결 중을 보이지 않고 어찌 됐는지 가른다. 가를 수 없는 조회는 다음으로 미룬다.
    fn accepted_ended(&mut self, next: &Observed, now: u64) -> Option<FailureKind> {
        // 시작하는 중은 서비스가 이 연결을 아직 붙들고 있다는 답이다. 한도는 그 뒤부터 센다.
        if self.starting {
            if let Some(accepted) = &mut self.accepted {
                accepted.since = now;
            }
            return None;
        }
        let mut accepted = self.accepted.take()?;
        if now > accepted.since + ACCEPTED_WAIT_SECONDS {
            return None;
        }
        accepted.blocked |= blocked_state(next);
        match next {
            Observed::Unreachable(_) => accepted.unreached = true,
            Observed::Unstated(_) => accepted.blocked_since = None,
            Observed::Off if accepted.blocked => return None,
            Observed::Off | Observed::OffBlocked(Config::Listed, Vpn::Off) => {
                return Some(FailureKind::ConnectStopped)
            }
            // 출구를 모르는 차단됨과 설정을 읽지 못한 막힌 꺼짐은 연결 프로세스가 살아 있는 동안에도 온다.
            Observed::OffBlocked(..) => return Some(FailureKind::ConnectNotYet),
            Observed::Active(active)
                if active.state == ActiveState::Blocked
                    && active.killswitch_active
                    && !accepted.unreached =>
            {
                match accepted.blocked_since {
                    // 서비스가 스스로 복구를 기다린다. 시도는 끝나지 않았다.
                    _ if active.awaiting_recovery => accepted.blocked_since = None,
                    Some(since) if now >= since + ACCEPTED_BLOCKED_SECONDS => {
                        return Some(FailureKind::ConnectNotYet)
                    }
                    Some(_) => {}
                    None => accepted.blocked_since = Some(now),
                }
            }
            // 연결 중을 봤거나 차단이 없다. 그 뒤는 그 화면이 말한다.
            _ => return None,
        }
        self.accepted = Some(accepted);
        None
    }

    /// 연결이나 서비스 시작을 보내기 직전에 부른다. 화면은 그대로 두고 누른 버튼만 진행으로 보인다.
    pub fn pressed(
        &mut self,
        act: &str,
        argument: Option<String>,
        current: Option<&Observed>,
        now: u64,
    ) {
        self.busy = Some(Busy {
            act: act.into(),
            argument,
            release: false,
            since: now,
            pressed_on: current.map(key).unwrap_or_default(),
        });
    }

    /// 취소나 해제를 보내기 직전에 부른다. 화면은 이때부터 "하는 중"이다.
    pub fn pressed_disconnect(&mut self, current: &Observed, now: u64) {
        let (cancel, open) = match current {
            Observed::Active(active) => (
                active.state == ActiveState::Connecting && active.killswitch_active,
                !active.killswitch_active,
            ),
            Observed::Exposed => (false, true),
            Observed::Unconfigured {
                killswitch_active, ..
            } => (false, !killswitch_active),
            _ => (false, false),
        };
        self.told.own_release = true;
        self.leaving = Some(Leaving {
            cancel: cancel || self.starting,
            open,
            since: now,
            waited_start: self.starting,
        });
        self.busy = Some(Busy {
            act: "disconnect".into(),
            argument: None,
            release: true,
            since: now,
            pressed_on: key(current),
        });
    }

    /// 서비스가 답하지 않을 때 무엇으로 보일지. 판정 전에는 버튼도 다시 시작 안내도 없는 모습이다.
    pub fn reach(&mut self, health: Health, now: u64) -> Reach {
        let since = match self.unreachable_since {
            Some((since, seen)) if seen == health => since,
            _ => now,
        };
        self.unreachable_since = Some((since, health));
        let waited = now.saturating_sub(since);
        match health {
            _ if waited < REACH_GRACE_SECONDS => Reach::Checking,
            Health::Stopped => Reach::Stopped,
            Health::NotInstalled => Reach::NotInstalled,
            Health::Running if waited <= HUNG_AFTER_SECONDS => Reach::Checking,
            Health::Running => Reach::Hung,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::{Active, Path};

    fn active(state: ActiveState) -> Observed {
        Observed::Active(Active {
            exit: "home".into(),
            state,
            path: Some(Path::Direct),
            killswitch_active: true,
            awaiting_recovery: false,
            last_checked_unix: None,
            error: None,
            relay_bytes: None,
        })
    }

    fn memory() -> Memory {
        Memory {
            exits: vec![Exit {
                name: "home".into(),
                kind: Some(Kind::Home),
            }],
            ..Memory::default()
        }
    }

    #[test]
    fn 연결을_시작한_곳은_직전에_본_상태로_정한다() {
        let mut memory = memory();
        let connecting = active(ActiveState::Connecting);
        memory.observe(Some(&Observed::Off), &connecting, 0);
        assert!(memory.from_off);
        memory.observe(Some(&connecting), &connecting, 1);
        assert!(memory.from_off);
        memory.observe(Some(&active(ActiveState::Blocked)), &connecting, 2);
        assert!(!memory.from_off);
        // 앱을 막 켜서 모르면 꺼짐에서 시작했다고 보지 않는다.
        let mut fresh = Memory::default();
        fresh.observe(None, &connecting, 0);
        assert!(!fresh.from_off);
    }

    #[test]
    fn 방화벽_안내는_첫_집_연결에만_남는다() {
        let mut memory = memory();
        let connecting = active(ActiveState::Connecting);
        let connected = active(ActiveState::Connected);
        memory.observe(Some(&Observed::Off), &connecting, 0);
        assert!(memory.firewall_note);
        memory.observe(Some(&connecting), &connected, 1);
        assert!(memory.firewall_note);
        memory.observe(Some(&connected), &Observed::Off, 2);
        memory.observe(Some(&Observed::Off), &connecting, 3);
        assert!(!memory.firewall_note);
    }

    #[test]
    fn 설명서를_열지_못한_줄은_화면이_바뀔_때까지_남는다() {
        let mut memory = memory();
        memory.guide_failed = true;
        memory.observe(Some(&Observed::Off), &Observed::Off, 0);
        assert!(memory.guide_failed);
        memory.observe(Some(&Observed::Off), &active(ActiveState::Connecting), 1);
        assert!(!memory.guide_failed);
    }

    #[test]
    fn 해제를_누르기_직전의_모습을_기억한다() {
        let mut memory = memory();
        let connecting = active(ActiveState::Connecting);
        memory.pressed_disconnect(&connecting, 10);
        assert_eq!(
            memory.leaving,
            Some(Leaving {
                cancel: true,
                open: false,
                since: 10,
                waited_start: false,
            })
        );
        memory.observe(Some(&connecting), &Observed::Pending, 11);
        memory.observe(Some(&Observed::Pending), &Observed::Off, 51);
        assert_eq!(memory.leaving, None);
    }

    #[test]
    fn 답_없이_끊긴_해제는_연결이_살아_있으면_이_앱의_해제가_아니다() {
        let mut memory = memory();
        let connected = active(ActiveState::Connected);
        let unknown = Observed::Unreachable(crate::view::Reach::Checking);
        memory.pressed_disconnect(&connected, 10);
        // 기다리는 동안에는 서비스가 아직 앞의 상태를 알려도 표시를 내리지 않는다.
        memory.observe(Some(&connected), &connected, 11);
        assert!(memory.told.own_release);
        // 답 없이 끊겼고 서비스도 닿지 않다가, 다시 닿으니 연결이 그대로다.
        memory.observe(Some(&connected), &unknown, 12);
        assert!(memory.told.own_release);
        // 잠깐 닿지 않은 것으로는 누른 때의 기억을 지우지 않는다.
        assert!(memory.busy.is_some());
        memory.busy = None;
        memory.observe(Some(&unknown), &connected, 20);
        assert!(!memory.told.own_release);
    }

    #[test]
    fn 시작하는_중에_누른_취소는_해제가_시작된_때부터_센다() {
        let mut memory = memory();
        memory.starting = true;
        // 차단됨에서 다시 연결을 누른 뒤다. 화면은 차단됨을 보고 있다.
        let blocked = active(ActiveState::Blocked);
        memory.pressed_disconnect(&blocked, 10);
        memory.observe(Some(&blocked), &blocked, 40);
        assert!(memory.leaving.as_ref().unwrap().waited_start);
        memory.observe(Some(&blocked), &Observed::Pending, 50);
        let leaving = memory.leaving.clone().unwrap();
        assert!(leaving.cancel && !leaving.waited_start);
        assert_eq!(leaving.since, 50);
    }

    #[test]
    fn 누른_명령은_상태가_바뀔_때까지_남는다() {
        let mut memory = memory();
        let connected = active(ActiveState::Connected);
        memory.pressed_disconnect(&connected, 10);
        // 서비스가 아직 연결됨을 알린다. 누른 것과 누르기 직전의 기억이 남는다.
        memory.observe(Some(&connected), &connected, 11);
        assert!(memory.busy.is_some());
        assert!(memory.leaving.is_some());
        memory.observe(Some(&connected), &Observed::Pending, 12);
        assert_eq!(memory.busy, None);
        assert!(memory.leaving.is_some());
    }

    #[test]
    fn 멈춤_판정은_잠깐_기다린_뒤에_한다() {
        let mut memory = memory();
        assert_eq!(memory.reach(Health::Stopped, 100), Reach::Checking);
        assert_eq!(memory.reach(Health::Stopped, 102), Reach::Checking);
        assert_eq!(memory.reach(Health::Stopped, 103), Reach::Stopped);
        // 멈춰 있던 서비스가 시작되면 뜨는 동안을 처음부터 다시 기다린다.
        assert_eq!(memory.reach(Health::Running, 200), Reach::Checking);
        assert_eq!(memory.reach(Health::Running, 210), Reach::Checking);
        assert_eq!(memory.reach(Health::Running, 211), Reach::Hung);
        assert_eq!(memory.reach(Health::NotInstalled, 211), Reach::Checking);
        assert_eq!(memory.reach(Health::NotInstalled, 214), Reach::NotInstalled);
        memory.observe(None, &Observed::Off, 215);
        assert_eq!(memory.reach(Health::Stopped, 216), Reach::Checking);
    }

    #[test]
    fn 서비스가_답하지_않은_조회는_해제의_기억을_건드리지_않는다() {
        let connecting = Observed::Active(Active {
            exit: "home".into(),
            state: ActiveState::Connecting,
            path: None,
            killswitch_active: true,
            awaiting_recovery: false,
            last_checked_unix: None,
            error: None,
            relay_bytes: None,
        });
        let checking = Observed::Unreachable(Reach::Checking);
        let mut memory = Memory::default();
        memory.pressed_disconnect(&connecting, 10);
        memory.observe(Some(&connecting), &Observed::Pending, 11);
        assert!(memory.busy.is_none());
        // 해제하는 중을 본 뒤 조회가 한 번 실패해도 취소라는 것과 센 시각이 남는다.
        memory.observe(Some(&Observed::Pending), &checking, 12);
        memory.observe(Some(&checking), &Observed::Pending, 13);
        let leaving = memory.leaving.as_ref().unwrap();
        assert!(leaving.cancel && leaving.since == 10);
        // 돌아와 꺼짐이면 지운다.
        memory.observe(Some(&Observed::Pending), &Observed::Off, 14);
        assert!(memory.leaving.is_none());
    }

    #[test]
    fn 답하는_서비스는_닿지_않은_시각을_남기지_않는다() {
        // 조회가 한 번 실패한 뒤 서비스가 연결을 시작하는 중으로 답한다(본 것이 없어 화면은 확인하는 중).
        let checking = Observed::Unreachable(Reach::Checking);
        let mut memory = Memory::default();
        memory.reach(Health::Running, 10);
        memory.observe(None, &checking, 10);
        assert!(memory.unreachable_since.is_some());
        memory.starting = true;
        memory.observe(Some(&checking), &checking, 11);
        assert!(memory.unreachable_since.is_none());
        // 한참 뒤의 실패 한 번은 유예부터 다시 센다.
        assert_eq!(memory.reach(Health::Running, 60), Reach::Checking);
    }
}
