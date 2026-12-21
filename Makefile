.PHONY: doctor test client-check lab-fixed lab-direct lab-blocked lab-exit lab-exit-blocked lab-clean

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

# M1: 클라우드 출구. 게이트웨이 설정에 pyroute2(.venv)를 쓴다.
lab-exit: .venv client/target/release/homevpn
	@bash lab/lab.sh exit

lab-exit-blocked: .venv client/target/release/homevpn
	@bash lab/lab.sh exit-blocked

lab-clean:
	@bash lab/lab.sh clean
