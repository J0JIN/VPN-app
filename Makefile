.PHONY: doctor test lab-fixed lab-direct lab-blocked lab-clean

doctor:
	@sh scripts/doctor.sh

# 표준 라이브러리만 쓰는 순수 로직 테스트. 권한과 가상환경이 필요 없다.
test:
	python3 -m unittest discover -s tests -v

.venv: pyproject.toml uv.lock
	uv sync --locked
	touch .venv

lab-fixed: .venv
	@bash lab/lab.sh fixed

# 합격 기준이 3회 연속 재현이라 세 번 돌린다.
lab-direct: .venv
	@for i in 1 2 3; do echo "== lab-direct $$i/3 =="; bash lab/lab.sh direct || exit 1; done

lab-blocked: .venv
	@bash lab/lab.sh blocked

lab-clean:
	@bash lab/lab.sh clean
