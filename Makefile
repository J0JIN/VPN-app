.PHONY: doctor test client-check lab-fixed lab-direct lab-blocked lab-measure lab-exit lab-exit-blocked lab-clean

doctor:
	@sh scripts/doctor.sh

# 표준 라이브러리만 쓰는 순수 로직 테스트. 권한과 가상환경이 필요 없다.
test:
	python3 -m unittest discover -s tests -v

# Rust 클라이언트의 형식, 정적 검사, 단위 테스트. 권한이 필요 없다.
client-check:
	cd client && cargo fmt --check
	cd client && cargo clippy --all-targets -- -D warnings
	cd client && cargo test

.venv: pyproject.toml uv.lock
	uv sync --locked
	touch .venv

client/target/release/homevpn: client/Cargo.toml client/Cargo.lock $(wildcard client/src/*.rs)
	cd client && cargo build --release --locked

lab-fixed: .venv
	@bash lab/lab.sh fixed

# 합격 기준이 3회 연속 재현이라 세 번 돌린다.
lab-direct: .venv
	@for i in 1 2 3; do echo "== lab-direct $$i/3 =="; bash lab/lab.sh direct || exit 1; done

lab-blocked: .venv
	@bash lab/lab.sh blocked

# 3회 반복해 흔들림을 본다. 같은 기기의 빌드(cargo, rustc)가 측정값을 흔들지 않게 끝나기를 기다린다.
lab-measure: .venv
	@for i in 1 2 3; do \
	  while pgrep -x 'cargo|rustc' > /dev/null; do echo "빌드 진행 중: 30초 대기"; sleep 30; done; \
	  echo "== lab-measure $$i/3 =="; bash lab/lab.sh measure || exit 1; \
	done

# M1: 클라우드 출구. 게이트웨이 설정에 pyroute2(.venv)를 쓴다.
lab-exit: .venv client/target/release/homevpn
	@bash lab/lab.sh exit

lab-exit-blocked: .venv client/target/release/homevpn
	@bash lab/lab.sh exit-blocked

lab-clean:
	@bash lab/lab.sh clean

# M2: lab-direct와 같은 망에서 후보 교환을 제어 서버(TLS 기기 인증)로 하고, 폐기 뒤 거부까지의 시간을 잰다. 3회.
.PHONY: lab-control
lab-control: .venv
	@for i in 1 2 3; do echo "== lab-control $$i/3 =="; bash lab/lab.sh control || exit 1; done

# M2 집 직접 연결 ①: lab/peer.py 대신 Rust 피어(homevpn peer, 어댑터 포함)로 같은 판정을 돌린다. 후보 교환은 제어 서버로만 한다.
.PHONY: lab-rust
lab-rust: .venv client/target/release/homevpn
	@HV_PEER=rust bash lab/lab.sh fixed
	@for i in 1 2 3; do echo "== lab-rust control $$i/3 =="; HV_PEER=rust bash lab/lab.sh control || exit 1; done
	@HV_PEER=rust bash lab/lab.sh blocked

# lab-measure와 같은 방법으로 Rust 어댑터의 비용을 잰다(루프백 시나리오 제외). 3회.
.PHONY: lab-measure-rust
lab-measure-rust: .venv client/target/release/homevpn
	@for i in 1 2 3; do \
	  while pgrep -x 'cargo|rustc' > /dev/null; do echo "빌드 진행 중: 30초 대기"; sleep 30; done; \
	  echo "== lab-measure-rust $$i/3 =="; HV_PEER=rust bash lab/lab.sh measure || exit 1; \
	done

# 서울 서버용 STUN 응답기(scripts/stun_responder.py)와 그 nft 규칙으로 STUN만 바꿔 lab-rust, lab-agent, lab-home을 돌린다.
.PHONY: lab-stun
lab-stun: .venv client/target/release/homevpn
	@HV_STUN=responder $(MAKE) --no-print-directory lab-rust lab-agent lab-home

# M2 집 직접 연결 ②: home에 Home Agent(homevpn agent)를 띄우고 전달·NAT, 집 LAN·관리 포트 차단, 재연결,
# 제어 서버 불통 유예, 폐기 뒤 끊기까지의 시간을 본다. 3회.
.PHONY: lab-agent
lab-agent: .venv client/target/release/homevpn
	@for i in 1 2 3; do echo "== lab-agent $$i/3 =="; bash lab/lab.sh agent || exit 1; done

# M2: cli의 `homevpn connect home --path direct`와 home의 Home Agent. 연결, 누수, 해제, 폐기 / 막힌 경우의 BLOCKED.
.PHONY: lab-home lab-home-blocked
lab-home: .venv client/target/release/homevpn
	@bash lab/lab.sh home

lab-home-blocked: .venv client/target/release/homevpn
	@bash lab/lab.sh home-blocked

# 기기 폐기 스크립트(scripts/revoke_device.py): 제어 서버와 게이트웨이를 함께, 한쪽만 실패, 같은 키, 다른 피어 유지.
.PHONY: lab-revoke
lab-revoke: .venv
	@bash lab/lab.sh revoke

# M2 8항 준비: 임시 EC2에서 돌릴 lab/real_home.sh의 흐름, 누수 판정, 호스트 되돌리기를 실험망에서 확인한다.
.PHONY: lab-real-home
lab-real-home: .venv client/target/release/homevpn
	@bash lab/lab.sh real-home

# M3 집 중계 서버(homevpn relay): 제어 서버의 자격 증명으로 두 NAT 뒤의 기기가 중계로 주고받는다.
# 대상 제한, 잘못된 패킷, 응답 제한, 한도, 쌍 취소와 폐기, 제어 서버 불통. 3회. TURN 클라이언트는 lab/turn_client.py(표준 라이브러리)다.
.PHONY: lab-relay
lab-relay: .venv client/target/release/homevpn
	@for i in 1 2 3; do echo "== lab-relay $$i/3 =="; bash lab/lab.sh relay || exit 1; done

# M3 집 연결의 중계: auto·relay, 막힘, 한도 소진, 다시 연결. HV_OLD=<M3 전 저장소 폴더(빌드됨)>를 주면 옛 판과의 조합도 본다.
.PHONY: lab-home-relay
lab-home-relay: .venv client/target/release/homevpn
	@bash lab/lab.sh home-relay

# M3 집 연결의 복구(RECOVERING): 주소·NAT 교체, 직접과 중계의 전환, Agent 재시작, 5분 한도, 해제, 강제 종료, 폐기, 한도 소진. 약 20분.
.PHONY: lab-home-recovery
lab-home-recovery: .venv client/target/release/homevpn
	@bash lab/lab.sh home-recovery
