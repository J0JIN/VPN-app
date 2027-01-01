//! Worker의 흐름을 스레드 없이 돌리는 시험. 조회의 답과 명령의 결과를 직접 넣는다.
//! 화면·상자·알림은 view의 순수 함수로 읽는다.

use super::*;
use service::{Active, Exit, Kind};

const STOPPED: Svc = Svc::Down(Health::Stopped);
const RUNNING: Svc = Svc::Down(Health::Running);

#[derive(Clone, Copy)]
enum Svc {
    /// 서비스가 답하지 않는다.
    Down(Health),
    Off,
    Starting,
    Pending,
    On(ActiveState),
    /// 차단됨인데 차단표가 없다.
    Exposed,
    /// 차단됨인데 서비스가 스스로 복구를 기다린다.
    Awaiting,
    /// 차단됨인데 출구를 모른다.
    Lost,
    /// 설정 파일을 읽지 못했고 차단만 있다. 소유권을 가진 연결 프로세스는 없다.
    Unreadable,
    /// 꺼짐인데 차단이 남았다.
    OffBlocked,
    /// 답은 했지만 상태를 주지 못했다.
    Unstated,
    /// 설정 파일이 없는 꺼짐. 차단도 연결 프로세스도 없다.
    NoConfig,
}

struct Flow {
    worker: Worker,
    toasts: Vec<String>,
}

fn flow() -> Flow {
    CLOCK.with(|clock| clock.set(1000));
    let (messages, _) = channel();
    Flow {
        worker: Worker::new(messages, Arc::new(Mutex::new(View::default()))),
        toasts: Vec::new(),
    }
}

impl Flow {
    fn wait(&mut self, seconds: u64) {
        for _ in 0..seconds {
            CLOCK.with(|clock| clock.set(clock.get() + 1));
            self.toast();
        }
    }

    fn toast(&mut self) {
        if let Some(observed) = self.worker.observed.clone() {
            if let Some(toast) = view::toast(&observed, &mut self.worker.memory, false, now()) {
                self.toasts.push(toast.title);
            }
        }
    }

    /// 조회 하나의 답. 명령 뒤에 나가 있던 낡은 조회는 버려지므로 한 번 더 답한다.
    fn poll(&mut self, service: Svc) {
        if !self.worker.asking {
            self.worker.ask(false);
        }
        while !self.worker.answered(asked(service)) {}
        self.toast();
    }

    fn act(&mut self, name: &str, argument: Option<&str>) {
        self.worker.act(name, argument.map(String::from));
    }

    fn view(&self) -> View {
        view::view(
            self.worker.observed.as_ref().unwrap(),
            &self.worker.memory,
            now(),
        )
    }

    /// 실패 상자의 제목.
    fn failure(&self) -> Option<String> {
        self.view().failure.and_then(|failure| failure.title)
    }

    fn has(&self, act: &str) -> bool {
        let made = self.view();
        let mut actions = made.actions.iter().chain(
            made.cards
                .iter()
                .flat_map(|card| &card.items)
                .map(|item| &item.action),
        );
        actions.any(|action| action.act == act && !action.disabled)
    }
}

fn asked(service: Svc) -> Asked {
    let exits = Exits::List {
        exits: vec![Exit {
            name: "home".into(),
            kind: Some(Kind::Home),
        }],
        connect_timeout_seconds: 40,
    };
    let status = match service {
        Svc::Down(_) => Err(Unreachable),
        Svc::Off | Svc::OffBlocked => Ok(Reply::Off {
            killswitch_active: matches!(service, Svc::OffBlocked),
        }),
        Svc::Unstated => Ok(Reply::Unstated("상태를 확인하지 못함".into())),
        Svc::NoConfig => Ok(Reply::Unconfigured {
            unreadable: None,
            killswitch_active: false,
            connection_process: false,
        }),
        Svc::Lost => Ok(Reply::BlockedUnknown {
            killswitch_active: true,
        }),
        Svc::Unreadable => Ok(Reply::Unconfigured {
            unreadable: Some("설정 오류".into()),
            killswitch_active: true,
            connection_process: false,
        }),
        Svc::Starting => Ok(Reply::Starting),
        Svc::Pending => Ok(Reply::Pending),
        Svc::On(_) | Svc::Exposed | Svc::Awaiting => Ok(Reply::Active(Active {
            exit: "home".into(),
            state: match service {
                Svc::On(state) => state,
                _ => ActiveState::Blocked,
            },
            path: None,
            killswitch_active: !matches!(service, Svc::Exposed),
            awaiting_recovery: matches!(service, Svc::Awaiting),
            last_checked_unix: None,
            error: None,
            relay_bytes: None,
        })),
    };
    Asked {
        exits: status.is_ok().then_some(Ok(exits)),
        health: match service {
            Svc::Down(health) => Some(health),
            _ => None,
        },
        status,
    }
}

const NO_RELEASE_ANSWER: &str = "해제 명령의 답을 받지 못했습니다";

#[test]
fn 답_없는_해제_뒤_서비스_시작으로_돌아와_그대로면_알린다() {
    // 4회 지적 1(T7).
    let mut flow = flow();
    flow.poll(Svc::On(ActiveState::Connected));
    flow.act("disconnect", None);
    flow.poll(STOPPED);
    flow.worker.done(Sent::Disconnect, Err(Refused::Unknown));
    flow.poll(STOPPED);
    flow.wait(5);
    flow.poll(STOPPED);
    assert!(flow.failure().is_none() && flow.has("start"));
    flow.act("start", None);
    flow.worker.done(Sent::Start, Ok(()));
    flow.poll(Svc::On(ActiveState::Connected));
    assert_eq!(flow.failure().as_deref(), Some(NO_RELEASE_ANSWER));
    let memory = &flow.worker.memory;
    assert!(memory.busy.is_none() && memory.leaving.is_none() && !memory.told.own_release);
    assert!(flow.worker.deferred.is_empty());
}

#[test]
fn 답_없는_연결_뒤_서비스_시작으로_돌아와_그대로면_알린다() {
    // 4회 지적 1(T7b).
    let mut flow = flow();
    flow.poll(Svc::Off);
    flow.act("connect", Some("home"));
    flow.poll(STOPPED);
    flow.worker.done(Sent::Connect, Err(Refused::Unknown));
    flow.poll(STOPPED);
    flow.wait(5);
    flow.poll(STOPPED);
    flow.act("start", None);
    flow.worker.done(Sent::Start, Ok(()));
    flow.poll(Svc::Off);
    assert_eq!(
        flow.failure().as_deref(),
        Some("연결 명령의 답을 받지 못했습니다")
    );
}

#[test]
fn 해제하는_중을_본_뒤_조회_한_번의_실패로_취소가_해제로_바뀌지_않는다() {
    // 4회 지적 2(T1, T10).
    let mut flow = flow();
    flow.poll(Svc::On(ActiveState::Connecting));
    flow.act("disconnect", None);
    flow.worker.done(Sent::Disconnect, Ok(()));
    flow.poll(Svc::Pending);
    let title = flow.view().title;
    flow.wait(1);
    flow.poll(RUNNING);
    flow.wait(1);
    flow.poll(Svc::Pending);
    assert_eq!(flow.view().title, title);
    let leaving = flow.worker.memory.leaving.as_ref().unwrap();
    assert!(leaving.cancel && leaving.since == 1000);
}

#[test]
fn 시작하는_중으로_답한_서비스는_다음_실패에_유예부터_다시_센다() {
    // 4회 지적 3(T9). 본 것 없이 시작하는 중이어도 같다.
    for seen_off in [true, false] {
        let mut flow = flow();
        if seen_off {
            flow.poll(Svc::Off);
        }
        flow.poll(RUNNING);
        flow.wait(1);
        for _ in 0..35 {
            flow.poll(Svc::Starting);
            flow.wait(1);
        }
        assert!(flow.worker.memory.unreachable_since.is_none());
        flow.poll(RUNNING);
        assert_eq!(
            flow.worker.observed,
            Some(Observed::Unreachable(Reach::Checking))
        );
        assert!(flow.toasts.is_empty(), "{:?}", flow.toasts);
    }
}

#[test]
fn 본_것_없이_시작하는_중에_보내지_못한_취소는_미루지_않는다() {
    // 4회 지적 4(T2).
    let mut flow = flow();
    for _ in 0..11 {
        flow.poll(Svc::Starting);
        flow.wait(1);
    }
    assert!(flow.has("askCancel"));
    flow.act("disconnect", None);
    flow.worker
        .done(Sent::Disconnect, Err(Refused::Unreachable));
    flow.poll(Svc::Starting);
    assert_eq!(flow.failure().as_deref(), Some("취소하지 못했습니다"));
    assert!(flow.worker.deferred.is_empty());
}

#[test]
fn 받아들여진_늦은_취소가_꺼짐만_보고_끝나도_연결_버튼이_살아_있다() {
    // 3회 High. 해제하는 중(pending)을 조회가 놓쳤다.
    let mut flow = flow();
    flow.poll(Svc::Off);
    for _ in 0..11 {
        flow.poll(Svc::Starting);
        flow.wait(1);
    }
    flow.act("disconnect", None);
    flow.poll(Svc::Starting);
    flow.worker.done(Sent::Disconnect, Ok(()));
    flow.poll(Svc::Off);
    let memory = &flow.worker.memory;
    assert!(memory.busy.is_none() && memory.leaving.is_none());
    assert!(flow.has("connect"));
    assert!(flow.toasts.is_empty(), "{:?}", flow.toasts);
}

/// 서비스가 멈춘 것을 화면이 판정할 때까지 둔다("서비스 시작"이 나온다).
fn stopped(flow: &mut Flow) {
    flow.poll(STOPPED);
    flow.wait(5);
    flow.poll(STOPPED);
    assert!(flow.has("start"));
}

#[test]
fn 답_없는_늦은_취소의_증거는_서비스_시작에_깨지지_않는다() {
    // 5회 지적 1. 시작을 기다렸다는 것도 명령과 함께 간다.
    let mut flow = flow();
    flow.poll(Svc::Off);
    for _ in 0..11 {
        flow.poll(Svc::Starting);
        flow.wait(1);
    }
    flow.act("disconnect", None);
    flow.poll(STOPPED);
    flow.worker.done(Sent::Disconnect, Err(Refused::Unknown));
    stopped(&mut flow);
    flow.act("start", None);
    flow.worker.done(Sent::Start, Ok(()));
    flow.poll(Svc::On(ActiveState::Blocked));
    assert_eq!(
        flow.failure().as_deref(),
        Some("취소 명령의 답을 받지 못했습니다")
    );
}

#[test]
fn 실패한_서비스_시작은_해제의_기억을_지우지_않는다() {
    // 5회 지적 3. 자기 해제로 꺼졌으면 "VPN이 꺼졌습니다"를 보내지 않는다.
    for refused in [Refused::Failed(String::new()), Refused::Unknown] {
        let mut flow = flow();
        flow.poll(Svc::On(ActiveState::Connected));
        flow.act("disconnect", None);
        flow.poll(STOPPED);
        flow.worker.done(Sent::Disconnect, Err(Refused::Unknown));
        stopped(&mut flow);
        flow.act("start", None);
        flow.worker.done(Sent::Start, Err(refused));
        flow.poll(STOPPED);
        assert!(flow.worker.memory.told.own_release && flow.worker.memory.leaving.is_some());
        flow.act("start", None);
        flow.worker.done(Sent::Start, Ok(()));
        flow.poll(Svc::Off);
        flow.wait(2);
        assert!(
            flow.toasts.iter().all(|title| title != "VPN이 꺼졌습니다"),
            "{:?}",
            flow.toasts
        );
    }
}

#[test]
fn 시작_실패의_상자는_서비스가_답하면_사라진다() {
    // 5회 지적 4. 본 것 없이 시작하는 중이라 화면은 "확인하는 중" 그대로다.
    // 답하지 않는 채 판정만 바뀐 것(멈춤 → 확인하는 중)으로는 지우지 않는다. "서비스 시작" 버튼이 없는 동안에는
    // 그리지 않을 뿐이고, 멈춤으로 돌아오면 다시 보인다.
    for (next, kept) in [(RUNNING, true), (Svc::Starting, false)] {
        let mut flow = flow();
        stopped(&mut flow);
        flow.act("start", None);
        flow.worker.done(Sent::Start, Err(Refused::Unknown));
        flow.poll(STOPPED);
        assert!(flow.failure().is_some());
        flow.poll(next);
        assert_eq!(flow.failure(), None);
        assert!(!flow.has("start"));
        assert_eq!(flow.worker.memory.failure.is_some(), kept);
        stopped(&mut flow);
        assert_eq!(flow.failure().is_some(), kept);
    }
}

#[test]
fn 답_없는_해제_뒤_그대로면_진행_표시를_거두고_버튼을_되살린다() {
    let mut flow = flow();
    flow.poll(Svc::On(ActiveState::Connected));
    flow.act("disconnect", None);
    flow.worker.done(Sent::Disconnect, Err(Refused::Unknown));
    flow.poll(Svc::On(ActiveState::Connected));
    assert_eq!(flow.failure().as_deref(), Some(NO_RELEASE_ANSWER));
    assert!(flow.worker.memory.busy.is_none() && flow.has("disconnect"));
}

#[test]
fn 거부된_다시_연결의_꺼짐_알림은_다른_시작이_진행_중이면_보내지_않는다() {
    // 4회 Low 6. 꺼진 채 남은 때에만 "VPN이 꺼졌습니다"를 보낸다.
    for (after, told) in [(Svc::Off, true), (Svc::Starting, false)] {
        let mut flow = flow();
        flow.poll(Svc::On(ActiveState::Connected));
        flow.act("reconnect", Some("home"));
        flow.worker.done(Sent::Disconnect, Ok(()));
        flow.poll(Svc::Off);
        assert!(flow.worker.commanding && flow.worker.reconnecting);
        flow.worker
            .done(Sent::Connect, Err(Refused::Failed(String::new())));
        flow.poll(after);
        assert_eq!(flow.toasts.contains(&"VPN이 꺼졌습니다".to_string()), told);
    }
}

const TURNED_OFF: &str = "VPN이 꺼졌습니다";

#[test]
fn 답_없는_취소를_상자_없이_끝낸_뒤_다른_곳에서_꺼지면_알린다() {
    // 좁은 확인의 지적. 해제의 답만 끊기고 연결은 그대로 남았다. 이 앱의 해제는 끝난 것으로 본다.
    let mut flow = flow();
    flow.poll(Svc::On(ActiveState::Blocked));
    flow.act("connect", Some("home"));
    flow.poll(Svc::Starting);
    flow.act("disconnect", None);
    flow.worker.done(Sent::Disconnect, Err(Refused::Unknown));
    flow.poll(Svc::Starting);
    flow.worker
        .done(Sent::Connect, Err(Refused::Failed(String::new())));
    flow.poll(Svc::On(ActiveState::Blocked));
    assert!(!flow.worker.memory.told.own_release);
    flow.wait(60);
    flow.poll(Svc::Off);
    assert!(
        flow.toasts.iter().any(|title| title == TURNED_OFF),
        "{:?}",
        flow.toasts
    );
}

#[test]
fn 답만_끊긴_해제로_꺼졌으면_알리지_않는다() {
    // 자기 해제다. 꺼짐을 본 때에는 이 앱의 해제로 남긴다.
    let mut flow = flow();
    flow.poll(Svc::On(ActiveState::Connected));
    flow.act("disconnect", None);
    flow.worker.done(Sent::Disconnect, Err(Refused::Unknown));
    flow.poll(Svc::Off);
    flow.wait(2);
    assert!(flow.failure().is_none());
    assert!(
        flow.toasts.iter().all(|title| title != TURNED_OFF),
        "{:?}",
        flow.toasts
    );
}

#[test]
fn 거부된_다시_연결의_상자는_해제가_끝났다고_말한다() {
    // QA PC-01. 누른 때와 상태가 달라졌으니 "상태는 그대로"가 아니다. 까닭은 "자세히"에 둔다.
    let config = Refused::NoConfig("설정 오류".into());
    for refused in [Refused::Failed("까닭".into()), config] {
        let mut flow = flow();
        flow.poll(Svc::On(ActiveState::Connected));
        flow.act("reconnect", Some("home"));
        flow.worker.done(Sent::Disconnect, Ok(()));
        flow.poll(Svc::Off);
        flow.worker.done(Sent::Connect, Err(refused));
        flow.poll(Svc::Off);
        let failure = flow.view().failure.unwrap();
        assert_eq!(failure.title.as_deref(), Some("다시 연결하지 못했습니다"));
        // 이 상자는 자기 알림(꺼짐)만 보낸다.
        flow.poll(Svc::Off);
        assert!(
            flow.toasts
                .iter()
                .all(|title| title != "다시 연결하지 못했습니다"),
            "{:?}",
            flow.toasts
        );
        assert!(
            failure.text.starts_with("해제는 끝났지만"),
            "{}",
            failure.text
        );
        assert!(failure.detail.is_some());
        // 창을 숨긴 사람도 꺼진 채 남은 것을 안다.
        assert!(
            flow.toasts.iter().any(|title| title == TURNED_OFF),
            "{:?}",
            flow.toasts
        );
    }
}

#[test]
fn 방화벽_안내는_판정_전의_응답_없음_한_번에_사라지지_않는다() {
    // QA-C2-R1.
    let mut flow = flow();
    flow.poll(Svc::Off);
    flow.poll(Svc::On(ActiveState::Connecting));
    flow.poll(Svc::On(ActiveState::Connected));
    assert!(flow.view().firewall.is_some());
    flow.wait(1);
    flow.poll(RUNNING);
    flow.wait(1);
    flow.poll(Svc::On(ActiveState::Connected));
    assert!(flow.view().firewall.is_some());
    // 멈춤으로 판정된 응답 없음은 상태가 바뀐 것이다.
    flow.poll(STOPPED);
    flow.wait(4);
    flow.poll(STOPPED);
    flow.poll(Svc::On(ActiveState::Connected));
    assert!(flow.view().firewall.is_none());
}

#[test]
fn 연결하는_중을_보지_못한_첫_집_연결에도_방화벽_안내가_뜬다() {
    // C2-R3(명세 750행).
    let mut flow = flow();
    flow.poll(Svc::Off);
    flow.poll(Svc::On(ActiveState::Connected));
    assert!(flow.view().firewall.is_some());
    // 닫은 뒤와 한 번 보인 뒤에는 다시 뜨지 않는다.
    flow.act("dismissNote", None);
    assert!(flow.view().firewall.is_none());
    flow.poll(Svc::Off);
    flow.poll(Svc::On(ActiveState::Connected));
    assert!(flow.view().firewall.is_none());
}

#[test]
fn 앱을_켰을_때_이미_연결돼_있으면_방화벽_안내가_뜨지_않는다() {
    // 언제 연결됐는지 모른다. 답을 받지 못한 첫 조회는 상태로 치지 않는다.
    for first in [None, Some(RUNNING)] {
        let mut flow = flow();
        if let Some(unanswered) = first {
            flow.poll(unanswered);
        }
        flow.poll(Svc::On(ActiveState::Connected));
        assert!(flow.view().firewall.is_none());
        flow.poll(Svc::Off);
        flow.poll(Svc::On(ActiveState::Connected));
        assert!(flow.view().firewall.is_none());
    }
}

#[test]
fn 사용_안_함으로_둔_서비스의_시작_실패는_다시_시작을_권하지_않는다() {
    // 명세 793행(Windows의 실패 번호 1058).
    let mut flow = flow();
    stopped(&mut flow);
    flow.act("start", None);
    flow.worker
        .done(Sent::Start, Err(Refused::Disabled("1058".into())));
    flow.poll(STOPPED);
    let failure = flow.view().failure.unwrap();
    assert_eq!(
        failure.title.as_deref(),
        Some("서비스를 시작하지 못했습니다")
    );
    assert!(failure.text.contains("PC를 다시 시작해도 켜지지 않습니다."));
    assert!(failure.detail.unwrap().ends_with("1058"));
}

#[test]
fn 받아들여진_연결이_말없이_꺼짐으로_돌아오면_알린다() {
    // C2-R4(명세 15.12절).
    const STOPPED_TITLE: &str = "연결되지 않았습니다";
    let accepted = || {
        let mut flow = flow();
        flow.poll(Svc::Off);
        flow.act("connect", Some("home"));
        flow.worker.done(Sent::Connect, Ok(()));
        flow.poll(Svc::Starting);
        flow.wait(12);
        flow.poll(Svc::Starting);
        assert_eq!(flow.failure(), None);
        flow
    };
    let mut flow = accepted();
    flow.poll(Svc::Off);
    assert_eq!(flow.failure().as_deref(), Some(STOPPED_TITLE));
    assert_eq!(flow.toasts, [STOPPED_TITLE]);
    // 이어지는 꺼짐에는 남고 다시 알리지 않는다.
    flow.poll(Svc::Off);
    assert_eq!(flow.failure().as_deref(), Some(STOPPED_TITLE));
    assert_eq!(flow.toasts.len(), 1);

    // 답하지 않는 조회는 꺼짐이 아니다.
    let mut flow = accepted();
    flow.poll(RUNNING);
    assert_eq!(flow.failure(), None);
    flow.poll(Svc::Off);
    assert_eq!(flow.failure().as_deref(), Some(STOPPED_TITLE));

    // 연결 중을 본 뒤의 꺼짐은 시키지 않은 꺼짐의 몫이다.
    let mut flow = accepted();
    flow.poll(Svc::On(ActiveState::Connecting));
    flow.poll(Svc::Off);
    assert_eq!(flow.failure(), None);

    // 사용자가 취소했다.
    let mut flow = accepted();
    flow.act("disconnect", None);
    flow.worker.done(Sent::Disconnect, Ok(()));
    flow.poll(Svc::Off);
    assert_eq!(flow.failure(), None);
    assert!(flow.toasts.is_empty(), "{:?}", flow.toasts);

    // 이 앱이 보낸 연결이 아니다.
    let mut flow = self::flow();
    flow.poll(Svc::Off);
    flow.poll(Svc::Starting);
    flow.poll(Svc::Off);
    assert_eq!(flow.failure(), None);
    assert!(flow.toasts.is_empty(), "{:?}", flow.toasts);
}

#[test]
fn 답_없는_서비스_시작의_알림은_상자가_보일_때_한_번_나간다() {
    // 알림은 "열어서 확인하세요"라고 한다. 열었을 때 그 상자가 있어야 한다.
    const TITLE: &str = "서비스가 아직 시작되지 않았습니다";
    let told = |flow: &Flow| flow.toasts.iter().filter(|title| *title == TITLE).count();
    let mut flow = flow();
    stopped(&mut flow);
    flow.act("start", None);
    flow.worker.done(Sent::Start, Err(Refused::Unknown));
    // 시작을 받아들인 서비스는 뜨는 중이라 화면에 "서비스 시작" 버튼이 없다.
    flow.poll(RUNNING);
    assert_eq!(flow.failure(), None);
    assert_eq!(told(&flow), 0);
    stopped(&mut flow);
    assert_eq!(flow.failure().as_deref(), Some(TITLE));
    assert_eq!(told(&flow), 1);
    flow.poll(RUNNING);
    stopped(&mut flow);
    assert_eq!(told(&flow), 1);

    // 서비스가 답하면 알릴 것도 함께 지워진다.
    let mut flow = self::flow();
    stopped(&mut flow);
    flow.act("start", None);
    flow.worker.done(Sent::Start, Err(Refused::Unknown));
    flow.poll(RUNNING);
    flow.poll(Svc::Off);
    assert!(!flow.worker.memory.told.failure_untold);
    stopped(&mut flow);
    assert_eq!(told(&flow), 0);
}

#[test]
fn 창이_앞에_없을_때_뜬_실패_상자는_한_번_알린다() {
    // C2-R5(명세 15.12절). 흐름 시험의 알림은 창이 앞에 없는 때의 것이다.
    let mut flow = flow();
    flow.poll(Svc::Off);
    flow.act("connect", Some("home"));
    flow.worker
        .done(Sent::Connect, Err(Refused::Failed("거부".into())));
    flow.poll(Svc::Off);
    assert_eq!(flow.toasts, ["연결을 시작하지 못했습니다"]);
    flow.poll(Svc::Off);
    assert_eq!(flow.toasts.len(), 1);
    // 다시 눌러 다시 실패하면 다시 알린다.
    flow.act("connect", Some("home"));
    flow.worker.done(Sent::Connect, Err(Refused::Busy));
    flow.poll(Svc::Off);
    assert_eq!(flow.toasts.len(), 2);
    assert_eq!(flow.toasts[1], "지금은 할 수 없습니다");
}

#[test]
fn 메인_화면이_보이지_않을_때_바빠서_거부된_연결은_해제하는_중이어도_알린다() {
    // C2-R6. 누른 사람은 연결되는 줄 알고, 끝은 보호 없는 꺼짐이다.
    let mut flow = flow();
    flow.poll(Svc::Off);
    flow.act("connect", Some("home"));
    flow.worker.done(Sent::Connect, Err(Refused::Busy));
    flow.poll(Svc::Pending);
    assert_eq!(flow.failure().as_deref(), Some("지금은 할 수 없습니다"));
    assert_eq!(flow.toasts, ["지금은 할 수 없습니다"]);
    // 여느 상자처럼 상태가 바뀌면 지워진다.
    flow.poll(Svc::Off);
    assert_eq!(flow.failure(), None);

    // 메인 화면이 보이고 있으면 "해제하는 중" 화면이 스스로 말한다.
    let mut flow = self::flow();
    flow.worker.foreground = true;
    flow.poll(Svc::Off);
    flow.act("connect", Some("home"));
    flow.worker.done(Sent::Connect, Err(Refused::Busy));
    flow.poll(Svc::Pending);
    assert_eq!(flow.failure(), None);

    // 바빠서 거부된 해제는 그대로다. 진행 중인 해제가 바라던 결과다.
    let mut flow = self::flow();
    flow.poll(Svc::On(ActiveState::Connected));
    flow.act("disconnect", None);
    flow.worker.done(Sent::Disconnect, Err(Refused::Busy));
    flow.poll(Svc::Pending);
    assert_eq!(flow.failure(), None);
    assert!(flow.toasts.is_empty(), "{:?}", flow.toasts);
}

// 먼저 다시 해 보라고 한다(쥐는 프로세스가 사라진 때의 다시 해제는 풀렸다). 손 복구는 권하지 않는다.
// 지금 누르라는 버튼은 그 화면에 있을 때만 이름으로 가리킨다.
const NOT_HELD_RELEASE_STEPS: [&str; 2] = [
    "\"보호 없이 인터넷 쓰기…\"를 누르세요.",
    "PC를 다시 시작한 뒤 같은 버튼으로 푸세요.",
];
const NOT_HELD_RELEASE_STEPS_ELSEWHERE: [&str; 2] = [
    "다시 해 보세요.",
    "PC를 다시 시작하세요. 켜진 뒤 막혀 있으면 \"보호 없이 인터넷 쓰기…\"로 푸세요.",
];
const NOT_HELD_CONNECT_STEPS: [&str; 2] =
    ["다시 연결하세요.", "PC를 다시 시작한 뒤 다시 연결하세요."];

fn not_held() -> Refused {
    Refused::NotHeld("드라이버를 내릴 수 없음".into())
}

#[test]
fn 안전하게_끌_수_없어_멈춘_해제는_다시_시작을_권한다() {
    // driver_not_held(WS-06). 손 복구를 권하지 않는다.
    let mut flow = flow();
    flow.poll(Svc::On(ActiveState::Connected));
    flow.act("disconnect", None);
    flow.worker.done(Sent::Disconnect, Err(not_held()));
    flow.poll(Svc::On(ActiveState::Blocked));
    let failure = flow.view().failure.unwrap();
    assert_eq!(failure.title.as_deref(), Some("해제하지 못했습니다"));
    assert_eq!(
        failure.text,
        "지금은 VPN을 안전하게 끌 수 없어 해제를 멈췄습니다. 다시 해 보세요."
    );
    assert_eq!(failure.steps, NOT_HELD_RELEASE_STEPS);
    assert!(failure.detail.unwrap().ends_with("드라이버를 내릴 수 없음"));
    assert_eq!(failure.action, None);
    // 알림은 처음 차단됨이 된 것과 그 상자의 것, 둘이다. 한 번에 하나씩 나간다.
    flow.poll(Svc::On(ActiveState::Blocked));
    flow.poll(Svc::On(ActiveState::Blocked));
    assert_eq!(flow.toasts.len(), 2, "{:?}", flow.toasts);
    assert_eq!(flow.toasts[1], "해제하지 못했습니다");
    // 여느 실패 상자처럼 다음 조작에 사라진다.
    flow.act("disconnect", None);
    assert_eq!(flow.failure(), None);
}

#[test]
fn 안전하게_끌_수_없어_멈춘_취소는_보이는_상태를_가리킨다() {
    let mut flow = flow();
    flow.poll(Svc::On(ActiveState::Connecting));
    flow.act("disconnect", None);
    flow.worker.done(Sent::Disconnect, Err(not_held()));
    flow.poll(Svc::On(ActiveState::Connecting));
    let failure = flow.view().failure.unwrap();
    assert_eq!(failure.title.as_deref(), Some("취소하지 못했습니다"));
    assert_eq!(
        failure.text,
        "지금은 VPN을 안전하게 끌 수 없어 취소를 멈췄습니다. 다시 해 보세요."
    );
    assert_eq!(failure.steps, NOT_HELD_RELEASE_STEPS_ELSEWHERE);
}

#[test]
fn 안전하게_끌_수_없어_멈춘_해제_후_다시_연결은_상자_하나로_말하고_연결을_보내지_않는다() {
    let mut flow = flow();
    flow.poll(Svc::On(ActiveState::Connected));
    flow.act("reconnect", Some("home"));
    flow.worker.done(Sent::Disconnect, Err(not_held()));
    flow.poll(Svc::On(ActiveState::Blocked));
    let failure = flow.view().failure.unwrap();
    assert_eq!(failure.title.as_deref(), Some("해제하지 못했습니다"));
    assert_eq!(
        failure.text,
        "지금은 VPN을 안전하게 끌 수 없어 해제를 멈췄고, 다시 연결도 보내지 않았습니다."
    );
    assert_eq!(failure.steps, NOT_HELD_CONNECT_STEPS);
    // 뒤에 꺼짐을 봐도 예약한 연결은 나가지 않고, 버려진 다시 연결의 상자도 뜨지 않는다.
    flow.poll(Svc::Off);
    assert!(!flow.worker.commanding);
    assert_ne!(flow.failure().as_deref(), Some("다시 연결하지 못했습니다"));
    assert!(
        flow.toasts
            .iter()
            .all(|title| title != "다시 연결하지 못했습니다"),
        "{:?}",
        flow.toasts
    );
}

#[test]
fn 막힘에서_안전하게_정리할_수_없어_멈춘_다시_연결은_다시_시작을_권한다() {
    let mut flow = flow();
    flow.poll(Svc::On(ActiveState::Blocked));
    flow.act("connect", Some("home"));
    flow.worker.done(Sent::Connect, Err(not_held()));
    flow.poll(Svc::On(ActiveState::Blocked));
    let failure = flow.view().failure.unwrap();
    assert_eq!(failure.title.as_deref(), Some("연결을 시작하지 못했습니다"));
    assert_eq!(
        failure.text,
        "앞의 연결을 안전하게 정리할 수 없어 새로 연결하지 못했습니다."
    );
    assert_eq!(failure.steps, NOT_HELD_CONNECT_STEPS);
    assert_eq!(
        flow.toasts.last().map(String::as_str),
        Some("연결을 시작하지 못했습니다")
    );
}

// 다시 시작하면 열릴 수 있다는 경고는 다시 시작하라는 번호 안에 있다.
const NOT_CONFIRMED_CONNECT_STEPS: [&str; 2] = [
    "잠시 뒤 다시 연결하세요.",
    "PC를 다시 시작하세요. 켜지면 인터넷이 VPN 없이 열릴 수 있으니 바로 다시 연결하세요.",
];
const NOT_CONFIRMED_STEPS: [&str; 2] = [
    "잠시 뒤 다시 해 보세요.",
    "PC를 다시 시작하세요. 켜지면 인터넷이 VPN 없이 열릴 수 있습니다.",
];

fn not_confirmed() -> Refused {
    Refused::NotConfirmed("차단을 확인하지 못함".into())
}

#[test]
fn 차단을_확인하지_못해_멈춘_해제는_막혔다고_말하지_않는다() {
    // block_not_confirmed(WS-07). 답 뒤의 상태는 차단표 없는 차단됨이다.
    let mut flow = flow();
    flow.poll(Svc::On(ActiveState::Connected));
    flow.act("disconnect", None);
    flow.worker.done(Sent::Disconnect, Err(not_confirmed()));
    flow.poll(Svc::Exposed);
    let made = flow.view();
    assert_eq!(made.title, "보호되지 않고 있습니다");
    let failure = made.failure.unwrap();
    assert_eq!(failure.title.as_deref(), Some("해제하지 못했습니다"));
    assert_eq!(
        failure.text,
        "차단이 걸려 있는지 확인하지 못해 해제를 멈췄습니다. 잠시 뒤 다시 해 보세요."
    );
    assert_eq!(failure.steps, NOT_CONFIRMED_STEPS);
    assert!(failure.detail.unwrap().ends_with("차단을 확인하지 못함"));
    assert_eq!(failure.action, None);
    // 그 사이 서비스가 차단을 다시 걸면 상자는 사라지고 차단됨 화면이 말한다.
    flow.poll(Svc::On(ActiveState::Blocked));
    assert_eq!(flow.failure(), None);
}

#[test]
fn 차단을_확인하지_못해_멈춘_해제_후_다시_연결은_상자_하나로_말하고_연결을_보내지_않는다() {
    let mut flow = flow();
    flow.poll(Svc::Exposed);
    flow.act("reconnect", Some("home"));
    flow.worker.done(Sent::Disconnect, Err(not_confirmed()));
    flow.poll(Svc::Exposed);
    let failure = flow.view().failure.unwrap();
    assert_eq!(failure.title.as_deref(), Some("해제하지 못했습니다"));
    assert_eq!(
        failure.text,
        "차단이 걸려 있는지 확인하지 못해 해제를 멈췄고, 다시 연결도 보내지 않았습니다."
    );
    assert_eq!(failure.steps, NOT_CONFIRMED_CONNECT_STEPS);
    // 그 사이 꺼져도 예약한 연결은 나가지 않는다.
    flow.poll(Svc::Off);
    flow.poll(Svc::Off);
    assert!(!flow.worker.commanding);
    assert!(
        flow.toasts
            .iter()
            .all(|title| title != "다시 연결하지 못했습니다"),
        "{:?}",
        flow.toasts
    );
}

#[test]
fn 막힘에서_차단을_확인하지_못해_거부된_다시_연결은_곧_다시_연결하라고_말한다() {
    let mut flow = flow();
    flow.poll(Svc::On(ActiveState::Blocked));
    flow.act("connect", Some("home"));
    flow.worker.done(Sent::Connect, Err(not_confirmed()));
    flow.poll(Svc::Exposed);
    let failure = flow.view().failure.unwrap();
    assert_eq!(failure.title.as_deref(), Some("연결을 시작하지 못했습니다"));
    assert_eq!(
        failure.text,
        "차단이 걸려 있는지 확인하지 못해 새로 연결하지 못했습니다. 잠시 뒤 다시 연결해 보세요."
    );
    assert_eq!(failure.steps, NOT_CONFIRMED_CONNECT_STEPS);
}

#[test]
fn 해제가_거부된_해제_후_다시_연결은_해제하는_중이나_꺼짐이어도_버려졌다고_말한다() {
    // 리뷰 지적. 다른 곳이 먼저 시작한 해제와 겹쳐 바쁨으로 거부됐다. 화면은 해제하는 중을 거쳐 꺼진다.
    let mut flow = flow();
    flow.poll(Svc::Exposed);
    flow.act("reconnect", Some("home"));
    flow.worker.done(Sent::Disconnect, Err(Refused::Busy));
    flow.poll(Svc::Pending);
    let failure = flow.view().failure.unwrap();
    assert_eq!(failure.title.as_deref(), Some("다시 연결하지 못했습니다"));
    assert_eq!(failure.text, "연결을 시작하지 못했습니다.");
    flow.poll(Svc::Off);
    flow.poll(Svc::Off);
    assert!(!flow.worker.commanding);
    let failure = flow.view().failure.unwrap();
    assert_eq!(failure.title.as_deref(), Some("다시 연결하지 못했습니다"));
    assert_eq!(
        failure.text,
        "해제는 끝났지만 연결을 시작하지 못했습니다. 지금은 VPN 없이 나갑니다. 다시 보호하려면 연결하세요."
    );
    assert_eq!(flow.toasts.last().map(String::as_str), Some(TURNED_OFF));
}

#[test]
fn 실패로_답했는데_꺼진_해제_후_다시_연결은_서비스의_글과_함께_버려졌다고_말한다() {
    let mut flow = flow();
    flow.poll(Svc::Exposed);
    flow.act("reconnect", Some("home"));
    flow.worker.done(
        Sent::Disconnect,
        Err(Refused::Failed("연결 프로세스가 남아 있음".into())),
    );
    flow.poll(Svc::Off);
    flow.poll(Svc::Off);
    assert!(!flow.worker.commanding);
    let failure = flow.view().failure.unwrap();
    assert_eq!(failure.title.as_deref(), Some("다시 연결하지 못했습니다"));
    assert!(failure
        .text
        .starts_with("해제는 끝났지만 연결을 시작하지 못했습니다."));
    assert!(failure
        .detail
        .unwrap()
        .ends_with("연결 프로세스가 남아 있음"));
    assert_eq!(flow.toasts.last().map(String::as_str), Some(TURNED_OFF));
}

#[test]
fn 방화벽_안내는_새로_시작한_연결의_연결됨에만_뜬다() {
    // 리뷰 지적, 디자인 잠정안 3.11. 직전에 답을 받은 조회가 꺼짐, 연결하는 중, 연결을 시작하는 중일 때만 켠다.
    let shown = |before: &[Svc]| {
        let mut flow = flow();
        for service in before {
            flow.poll(*service);
        }
        flow.poll(Svc::On(ActiveState::Connected));
        flow.view().firewall.is_some()
    };
    // 앱을 켠 뒤 본 것이 다른 곳에서 시작한 연결(시작하는 중)뿐이어도 첫 연결이다.
    assert!(shown(&[Svc::Starting]));
    assert!(shown(&[Svc::On(ActiveState::Blocked), Svc::Starting]));
    // 답 없는 조회는 건너뛴다.
    assert!(shown(&[Svc::Off, RUNNING]));
    // 스스로 돌아온 연결, 해제하는 중이나 차단 없는 차단됨에서 돌아온 연결은 방금 시작한 연결이 아니다.
    assert!(!shown(&[Svc::On(ActiveState::Recovering)]));
    assert!(!shown(&[Svc::On(ActiveState::Blocked)]));
    assert!(!shown(&[Svc::Pending]));
    assert!(!shown(&[Svc::Exposed]));
    // 처음 본 것이 이미 연결됨이거나, 답 없음뿐이다가 연결됨이면 언제 연결됐는지 모른다.
    assert!(!shown(&[]));
    assert!(!shown(&[RUNNING]));
}

#[test]
fn 실패로_답한_해제_뒤의_상자는_다시_조회한_상태로_말한다() {
    // 디자인 잠정안 3.12. 서비스가 해제를 까닭 없는 실패로 답했다(누른 해제가 되돌려질 수 있다는 경고).
    let after = |reserved: bool, service: Svc| {
        let mut flow = flow();
        if reserved {
            flow.poll(Svc::Exposed);
            flow.act("reconnect", Some("home"));
        } else {
            flow.poll(Svc::On(ActiveState::Connected));
            flow.act("disconnect", None);
        }
        flow.worker.done(
            Sent::Disconnect,
            Err(Refused::Failed("연결 프로세스가 남아 있음".into())),
        );
        flow.poll(service);
        flow.poll(service);
        assert!(!flow.worker.commanding);
        // 이 상자의 알림은 따로 없다(꺼짐의 알림이 맡는다).
        assert!(
            flow.toasts.iter().all(|title| !title.contains("정리를")),
            "{:?}",
            flow.toasts
        );
        flow.view().failure.map(|failure| {
            assert!(failure
                .detail
                .unwrap()
                .ends_with("연결 프로세스가 남아 있음"));
            (failure.title.unwrap(), failure.text)
        })
    };
    let blocked = "잠시 뒤 다시 해 보세요.";
    let unstated = "지금 상태는 알 수 없습니다. 잠시 뒤 다시 해 보세요.";
    // 꺼졌고 차단도 없다: 해제는 됐다. 예약이 있었으면 버려진 연결을 말한다.
    assert_eq!(
        after(false, Svc::Off),
        Some((
            "해제는 됐지만 정리를 마치지 못했습니다".into(),
            "지금은 꺼져 있고 VPN 없이 나갑니다. 연결이 스스로 다시 시작되면 한 번 더 해제하세요. 되풀이되면 PC를 다시 시작하세요.".into()
        ))
    );
    let (title, text) = after(true, Svc::Off).unwrap();
    assert_eq!(title, "다시 연결하지 못했습니다");
    assert!(text.starts_with("해제는 끝났지만 연결을 시작하지 못했습니다."));
    // 차단이 남았거나 상태를 받지 못했으면 VPN 없이 나간다고 말하지 않는다.
    for reserved in [false, true] {
        let (title, text) = after(reserved, Svc::OffBlocked).unwrap();
        assert_eq!(title, "해제하지 못했습니다");
        assert_eq!(text, blocked);
        let (title, text) = after(reserved, Svc::Unstated).unwrap();
        assert_eq!(title, "해제하지 못했습니다");
        assert_eq!(text, unstated);
    }
    // 해제하는 중이면 그 화면이 말한다. 예약이 있었으면 버려진 연결만 말한다.
    assert_eq!(after(false, Svc::Pending), None);
    assert_eq!(
        after(true, Svc::Pending),
        Some((
            "다시 연결하지 못했습니다".into(),
            "연결을 시작하지 못했습니다.".into()
        ))
    );
}

#[test]
fn 바빠서_거부됐는데_꺼진_해제는_바라던_결과라_말하지_않는다() {
    let mut flow = flow();
    flow.poll(Svc::On(ActiveState::Connected));
    flow.act("disconnect", None);
    flow.worker.done(Sent::Disconnect, Err(Refused::Busy));
    flow.poll(Svc::Off);
    assert_eq!(flow.failure(), None);
}

#[test]
fn 버려진_다시_연결의_상자는_보호되지_않음으로_돌아와도_남는다() {
    // 리뷰 2회차. 겹친 다른 해제도 실패해 누르기 전의 화면으로 돌아왔다. 말없이 사라지면 안 된다.
    let mut flow = flow();
    flow.poll(Svc::Exposed);
    flow.act("reconnect", Some("home"));
    flow.worker.done(Sent::Disconnect, Err(Refused::Busy));
    flow.poll(Svc::Pending);
    flow.poll(Svc::Exposed);
    flow.poll(Svc::Exposed);
    let failure = flow.view().failure.unwrap();
    assert_eq!(failure.title.as_deref(), Some("다시 연결하지 못했습니다"));
    assert_eq!(failure.text, "연결을 시작하지 못했습니다.");
    // 보호되는 연결을 보면 지운다.
    flow.poll(Svc::On(ActiveState::Connected));
    assert_eq!(flow.failure(), None);
}

#[test]
fn 연결을_시작하는_중에_누른_해제_후_다시_연결도_버려지면_말한다() {
    // 리뷰 2회차. 다른 곳이 연결을 시작한 사이에 눌러 취소로 맡겨진 해제가 실패했다.
    let mut flow = flow();
    flow.poll(Svc::Exposed);
    flow.poll(Svc::Starting);
    flow.act("reconnect", Some("home"));
    flow.worker
        .done(Sent::Disconnect, Err(Refused::Failed("해제 실패".into())));
    flow.poll(Svc::Pending);
    assert_eq!(flow.failure().as_deref(), Some("다시 연결하지 못했습니다"));
    flow.poll(Svc::Off);
    flow.poll(Svc::Off);
    assert!(!flow.worker.commanding);
    assert_eq!(flow.failure().as_deref(), Some("다시 연결하지 못했습니다"));
}

#[test]
fn 먼저_버려진_다시_연결의_상자를_뒤늦은_해제의_실패가_덮지_않는다() {
    // 리뷰 3회차. 해제의 답보다 먼저 조회가 닿지 않아 예약이 버려졌다. 그 뒤의 실패 + 꺼짐은 그 상자에 남긴다.
    let mut flow = flow();
    flow.poll(Svc::Exposed);
    flow.act("reconnect", Some("home"));
    flow.poll(RUNNING);
    assert_eq!(flow.failure().as_deref(), Some("다시 연결하지 못했습니다"));
    flow.worker.done(
        Sent::Disconnect,
        Err(Refused::Failed("연결 프로세스가 남아 있음".into())),
    );
    flow.poll(Svc::Off);
    flow.poll(Svc::Off);
    assert_eq!(flow.failure().as_deref(), Some("다시 연결하지 못했습니다"));
    assert_eq!(flow.toasts.last().map(String::as_str), Some(TURNED_OFF));
    // 서비스의 글은 그 상자의 "자세히"에 싣는다.
    let detail = flow.view().failure.unwrap().detail.unwrap();
    assert!(detail.ends_with("연결 프로세스가 남아 있음"));
}

#[test]
fn 정리를_마치지_못한_상자는_꺼짐을_확인한_까닭_없는_실패에만_뜬다() {
    // 리뷰 3회차. 디자인 잠정안 3.12의 가장자리.
    const UNTIDY: &str = "해제는 됐지만 정리를 마치지 못했습니다";
    let failed = || Refused::Failed("연결 프로세스가 남아 있음".into());
    let released = |refused: Refused, after: &[Svc]| {
        let mut flow = flow();
        flow.poll(Svc::On(ActiveState::Connected));
        flow.act("disconnect", None);
        flow.worker.done(Sent::Disconnect, Err(refused));
        for service in after {
            flow.poll(*service);
        }
        flow.failure()
    };
    // 설정 파일이 없는 꺼짐도 꺼짐이다.
    assert_eq!(
        released(failed(), &[Svc::NoConfig]).as_deref(),
        Some(UNTIDY)
    );
    // 닿지 않는 동안 미뤄진 실패는 처음 닿은 조회의 상태로 가른다.
    assert_eq!(released(failed(), &[RUNNING]), None);
    assert_eq!(
        released(failed(), &[RUNNING, Svc::Off]).as_deref(),
        Some(UNTIDY)
    );
    // 서비스가 스스로 멈춘 까닭을 말한 실패는 꺼졌으면 바라던 결과다.
    assert_eq!(
        released(Refused::NotHeld("드라이버를 쥐지 못함".into()), &[Svc::Off]),
        None
    );
    assert_eq!(
        released(
            Refused::NotConfirmed("차단을 확인하지 못함".into()),
            &[Svc::Off]
        ),
        None
    );
    // 연결을 시작하는 중의 꺼짐은 꺼진 것이 아니다. 누른 것은 취소이고 되지 않았다.
    // 취소가 실패로 답했는데 꺼졌으면 취소는 됐다고 말한다.
    let cancelled = |after: Svc| {
        let mut flow = flow();
        flow.poll(Svc::Off);
        flow.poll(Svc::Starting);
        flow.act("disconnect", None);
        flow.worker.done(Sent::Disconnect, Err(failed()));
        flow.poll(after);
        flow.failure()
    };
    assert_eq!(
        cancelled(Svc::Starting).as_deref(),
        Some("취소하지 못했습니다")
    );
    assert_eq!(
        cancelled(Svc::Off).as_deref(),
        Some("취소는 됐지만 정리를 마치지 못했습니다")
    );
}

const NOT_YET: &str = "아직 연결되지 않았습니다";

/// 차단됨에서 누른 다시 연결을 서비스가 받아들였고, 그 답 뒤의 첫 조회까지 왔다.
fn reconnect_accepted(first: Svc) -> Flow {
    let mut flow = flow();
    flow.poll(Svc::On(ActiveState::Blocked));
    flow.act("connect", Some("home"));
    flow.worker.done(Sent::Connect, Ok(()));
    flow.poll(first);
    flow
}

#[test]
fn 받아들여진_다시_연결이_연결_중_없이_차단됨에_머물면_아직_연결되지_않았다고_말한다() {
    // 디자인 3.15. 화면은 이 차단됨이 끝난 시도의 것인지 가르지 못한다. 멈췄다고 하지 않는다.
    let blocked = Svc::On(ActiveState::Blocked);
    let mut flow = reconnect_accepted(blocked);
    assert_eq!(flow.failure(), None);
    // 가르는 동안은 자주 묻는다.
    assert!(flow.worker.fast());
    // 서비스는 0.5초 안에 다시 물으면 같은 답을 준다. 같은 때의 답은 두 번째로 치지 않는다.
    flow.poll(blocked);
    assert_eq!(flow.failure(), None);
    flow.wait(1);
    flow.poll(blocked);
    assert_eq!(flow.failure(), None);
    flow.wait(1);
    flow.poll(blocked);
    let failure = flow.view().failure.unwrap();
    assert_eq!(failure.title.as_deref(), Some(NOT_YET));
    assert_eq!(
        failure.text,
        "연결을 시작했지만 인터넷은 막혀 있습니다. 조금 뒤에도 그대로면 아래에서 다시 연결하거나 차단을 푸세요."
    );
    assert_eq!(flow.toasts, ["보호를 위해 인터넷을 막았습니다", NOT_YET]);
    assert!(!flow.worker.fast());
    // 이어지는 차단됨에는 남고 다시 알리지 않는다.
    flow.wait(5);
    flow.poll(blocked);
    assert_eq!(flow.failure().as_deref(), Some(NOT_YET));
    assert_eq!(flow.toasts.len(), 2);
    // 시도가 살아 있었다. 뒤늦게 연결 중이 되면 상자를 거둔다.
    flow.poll(Svc::On(ActiveState::Connecting));
    assert_eq!(flow.failure(), None);
}

#[test]
fn 받아들여진_다시_연결이_연결_중을_보인_뒤의_차단됨에는_상자가_없다() {
    let blocked = Svc::On(ActiveState::Blocked);
    for seen in [
        ActiveState::Connecting,
        ActiveState::Recovering,
        ActiveState::Connected,
    ] {
        let mut flow = reconnect_accepted(Svc::On(seen));
        flow.poll(blocked);
        flow.wait(3);
        flow.poll(blocked);
        assert_eq!(flow.failure(), None, "{seen:?}");
    }
}

#[test]
fn 받아들여진_다시_연결의_판단은_복구를_기다리는_동안과_상태를_받지_못한_동안_미룬다() {
    let blocked = Svc::On(ActiveState::Blocked);
    for waiting in [Svc::Awaiting, Svc::Unstated] {
        let mut flow = reconnect_accepted(waiting);
        flow.wait(3);
        flow.poll(waiting);
        assert_ne!(flow.failure().as_deref(), Some(NOT_YET));
        // 미룬 동안은 차단됨을 본 것으로 세지 않는다.
        flow.poll(blocked);
        assert_ne!(flow.failure().as_deref(), Some(NOT_YET));
        flow.wait(2);
        flow.poll(blocked);
        assert_eq!(flow.failure().as_deref(), Some(NOT_YET));

        // 차단됨 사이에 끼어도 같다. 이어 받은 두 번만 센다.
        let mut flow = reconnect_accepted(blocked);
        flow.wait(3);
        flow.poll(waiting);
        flow.poll(blocked);
        assert_ne!(flow.failure().as_deref(), Some(NOT_YET));
        flow.wait(2);
        flow.poll(blocked);
        assert_eq!(flow.failure().as_deref(), Some(NOT_YET));
    }
}

#[test]
fn 받아들여진_다시_연결_뒤_서비스에_닿지_않았으면_차단됨을_두고_말하지_않는다() {
    // 그 사이 서비스가 다시 시작했을 수 있다. 앞 연결의 상태가 그대로 온다(m5-pipe.md).
    let blocked = Svc::On(ActiveState::Blocked);
    let mut flow = reconnect_accepted(RUNNING);
    flow.poll(blocked);
    flow.wait(3);
    flow.poll(blocked);
    assert_eq!(flow.failure(), None);

    // 첫 차단됨 뒤에 닿지 않은 때도 같다.
    let mut flow = reconnect_accepted(blocked);
    flow.poll(RUNNING);
    flow.wait(3);
    flow.poll(blocked);
    flow.wait(3);
    flow.poll(blocked);
    assert_eq!(flow.failure(), None);
}

#[test]
fn 받아들여진_다시_연결이_보호되지_않음으로_돌아오면_상자가_없다() {
    // 차단이 없으면 앞 연결의 상태가 그대로 올 수 있다. 화면이 스스로 말한다.
    let mut flow = reconnect_accepted(Svc::Exposed);
    flow.wait(3);
    flow.poll(Svc::Exposed);
    assert_eq!(flow.failure(), None);
    // 그 뒤의 차단됨도 이 연결의 것으로 세지 않는다.
    flow.poll(Svc::On(ActiveState::Blocked));
    flow.wait(3);
    flow.poll(Svc::On(ActiveState::Blocked));
    assert_eq!(flow.failure(), None);
}

#[test]
fn 받아들여진_연결_뒤_차단됨이던_것이_꺼지면_이_연결이_멈췄다고_하지_않는다() {
    // 서비스는 스스로 차단을 풀지 않는다. 차단됨에서 꺼짐으로 가는 것은 다른 곳의 해제다.
    const OFF: &str = "VPN이 꺼졌습니다";
    let blocked = Svc::On(ActiveState::Blocked);
    let released = |mut flow: Flow| {
        flow.poll(Svc::Off);
        assert_eq!(flow.failure(), None);
        assert_eq!(flow.toasts.last().map(String::as_str), Some(OFF));
        assert!(!flow
            .toasts
            .iter()
            .any(|title| title == "연결되지 않았습니다"));
    };
    released(reconnect_accepted(blocked));
    released(reconnect_accepted(Svc::Awaiting));
    // 누른 때가 차단됨이었으면 그 뒤 차단됨을 보지 못했어도 같다.
    released(reconnect_accepted(Svc::Starting));
    // 꺼짐에서 누른 연결이 차단됨으로 끝난 뒤.
    let mut flow = flow();
    flow.poll(Svc::Off);
    flow.act("connect", Some("home"));
    flow.worker.done(Sent::Connect, Ok(()));
    flow.poll(blocked);
    released(flow);
    // 답이 오기 전의 조회가 화면을 바꿔도 누른 때가 차단됨이었던 것은 남는다.
    for before_answer in [RUNNING, Svc::On(ActiveState::Connecting)] {
        let mut flow = self::flow();
        flow.poll(blocked);
        flow.act("connect", Some("home"));
        flow.poll(before_answer);
        flow.worker.done(Sent::Connect, Ok(()));
        released(flow);
    }

    // "해제 후 다시 연결"은 해제가 끝난 꺼짐에서 연결을 보낸다. 그 연결이 꺼짐으로 돌아오면 말한다.
    let mut flow = self::flow();
    flow.poll(Svc::On(ActiveState::Connected));
    flow.act("reconnect", Some("home"));
    flow.worker.done(Sent::Disconnect, Ok(()));
    flow.poll(Svc::Off);
    flow.worker.done(Sent::Connect, Ok(()));
    flow.poll(Svc::Off);
    assert_eq!(flow.failure().as_deref(), Some("연결되지 않았습니다"));
}

#[test]
fn 받아들여진_연결의_판단은_오래_미루지_않는다() {
    // 서비스가 새 연결의 첫 상태를 쓰기까지는 길어야 30초다. 그보다 늦은 꺼짐이나
    // 차단됨은 이 연결의 것이라고 말할 수 없다(다른 창의 해제일 수 있다).
    for waiting in [Svc::Unstated, RUNNING] {
        let mut flow = reconnect_accepted(waiting);
        flow.wait(41);
        flow.poll(waiting);
        flow.poll(Svc::Off);
        assert_eq!(flow.failure(), None);
        assert!(flow
            .toasts
            .iter()
            .all(|toast| toast != "연결되지 않았습니다"));

        let mut flow = reconnect_accepted(waiting);
        flow.wait(41);
        flow.poll(Svc::On(ActiveState::Blocked));
        flow.wait(3);
        flow.poll(Svc::On(ActiveState::Blocked));
        assert_eq!(flow.failure(), None);
        assert!(!flow.worker.fast());

        // 한도 안의 꺼짐은 말한다. 꺼짐에서 누른 연결이다(차단됨에서 누른 것의 꺼짐은 다른 곳의 해제다).
        let mut flow = self::flow();
        flow.poll(Svc::Off);
        flow.act("connect", Some("home"));
        flow.worker.done(Sent::Connect, Ok(()));
        flow.poll(waiting);
        flow.wait(30);
        flow.poll(Svc::Off);
        assert_eq!(flow.failure().as_deref(), Some("연결되지 않았습니다"));

        // 차단됨을 본 뒤의 막힌 꺼짐은 차단이 남아 있어 다른 곳의 해제가 아니다. 멈췄다고 말한다.
        let mut flow = reconnect_accepted(Svc::On(ActiveState::Blocked));
        flow.wait(1);
        flow.poll(Svc::OffBlocked);
        assert_eq!(flow.failure().as_deref(), Some("연결되지 않았습니다"));
    }
}

#[test]
fn 받아들여진_연결_뒤_연결_버튼이_없는_막힌_화면에서는_멈췄다고_하지_않는다() {
    // 두 답은 연결 프로세스가 살아 있는 동안에도 올 수 있다(서비스 쪽이 코드로 확인).
    for stuck in [Svc::Lost, Svc::Unreadable] {
        let mut flow = reconnect_accepted(stuck);
        let failure = flow.view().failure.unwrap();
        assert_eq!(failure.title.as_deref(), Some(NOT_YET));
        assert_eq!(
            failure.text,
            "연결을 시작했지만 인터넷은 막혀 있습니다. 조금 뒤에도 그대로면 아래에서 차단을 풀 수 있습니다."
        );
        assert!(!flow.has("connect") && flow.has("askRelease"));
        // 알림은 막힌 화면의 것 그대로다.
        flow.poll(stuck);
        assert!(flow.toasts.iter().all(|toast| toast != NOT_YET));
    }
}

#[test]
fn 시작하는_중이_길었던_연결이_꺼지면_멈췄다고_말한다() {
    // 시작하는 중은 서비스가 이 연결을 아직 붙들고 있다는 답이다. 그동안은 한도를 세지 않는다.
    let mut flow = flow();
    flow.poll(Svc::Off);
    flow.act("connect", Some("home"));
    flow.worker.done(Sent::Connect, Ok(()));
    for _ in 0..45 {
        flow.wait(1);
        flow.poll(Svc::Starting);
    }
    assert_eq!(flow.failure(), None);
    flow.poll(Svc::Off);
    assert_eq!(flow.failure().as_deref(), Some("연결되지 않았습니다"));
}

#[test]
fn 차단이_있는_화면은_창이_보일_때만_자주_묻는다() {
    for (row, (service, blocking)) in [
        (Svc::On(ActiveState::Blocked), true),
        (Svc::OffBlocked, true),
        (Svc::Lost, true),
        (Svc::Unreadable, true),
        (Svc::On(ActiveState::Connected), false),
        (Svc::Off, false),
        (Svc::Exposed, false),
        (Svc::Unstated, false),
        (Svc::NoConfig, false),
    ]
    .into_iter()
    .enumerate()
    {
        let mut flow = flow();
        flow.poll(service);
        assert!(!flow.worker.fast(), "{row}: 숨은 창");
        // 숨어 있던 창이 보이면 그 박자에 한 번 묻고, 이어서 보이는 동안에는 상태로만 가른다.
        assert!(flow.worker.shown(true), "{row}");
        assert!(!flow.worker.shown(true), "{row}");
        assert_eq!(flow.worker.fast(), blocking, "{row}: 보이는 창");
        assert!(!flow.worker.shown(false), "{row}");
        assert!(!flow.worker.fast(), "{row}: 다시 숨은 창");
    }
    // 설정을 읽지 못하는데 연결 프로세스가 있는 답은 차단이 있을 때만 든다.
    for killswitch_active in [true, false] {
        let mut flow = flow();
        flow.worker.observed = Some(Observed::Unconfigured {
            unreadable: None,
            killswitch_active,
        });
        assert!(!flow.worker.fast());
        flow.worker.shown(true);
        assert_eq!(flow.worker.fast(), killswitch_active);
    }
    // 전부터 자주 묻던 상태는 창이 숨어 있어도 그대로 자주 묻는다.
    for (row, service) in [
        Svc::On(ActiveState::Connecting),
        Svc::On(ActiveState::Recovering),
        Svc::Awaiting,
        Svc::Pending,
        Svc::Down(Health::Stopped),
    ]
    .into_iter()
    .enumerate()
    {
        let mut flow = flow();
        flow.poll(service);
        assert!(flow.worker.fast(), "{row}");
    }
}

// 설명서 파일을 실행 파일 옆에 실제로 만든다. 여는 시험과 나누면 함께 돌다가 브라우저가 뜬다.
#[test]
fn 설명서는_파일이_있을_때만_보이고_열지_못해도_실패_상자와_예약은_그대로다() {
    let mut flow = flow();
    let (messages, received) = channel();
    flow.worker.messages = messages;
    let file = std::env::current_exe().unwrap().with_file_name(GUIDE_FILE);
    std::fs::write(&file, "").unwrap();
    flow.poll(Svc::NoConfig);
    std::fs::remove_file(&file).unwrap();
    assert!(flow.view().guide.is_some());
    flow.poll(Svc::NoConfig);
    assert!(flow.view().guide.is_none());

    flow.worker.fail(FailureKind::Connect);
    flow.worker.then_connect = Some("home".into());
    flow.worker.commanding = true;
    flow.act("openGuide", None);
    assert!(flow.failure().is_some());
    assert_eq!(flow.worker.then_connect.as_deref(), Some("home"));
    let Ok(Message::Guide(opened)) = received.recv_timeout(Duration::from_secs(10)) else {
        panic!("여는 일의 답이 없다");
    };
    assert!(!opened);

    flow.worker.guide_opened(opened);
    assert!(flow.worker.memory.guide_failed);
    // 다시 누르면 답이 오기 전에 앞의 줄부터 지운다.
    flow.act("openGuide", None);
    assert!(!flow.worker.memory.guide_failed);
    flow.worker.guide_opened(true);
    assert!(!flow.worker.memory.guide_failed);
}
