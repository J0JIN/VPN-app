.PHONY: doctor test lab-fixed lab-direct lab-blocked lab-measure lab-clean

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

# 3회 반복해 흔들림을 본다. 같은 기기의 빌드(cargo, rustc)가 측정값을 흔들지 않게 끝나기를 기다린다.
lab-measure: .venv
	@for i in 1 2 3; do \
	  while pgrep -x 'cargo|rustc' > /dev/null; do echo "빌드 진행 중: 30초 대기"; sleep 30; done; \
	  echo "== lab-measure $$i/3 =="; bash lab/lab.sh measure || exit 1; \
	done

lab-clean:
	@bash lab/lab.sh clean
