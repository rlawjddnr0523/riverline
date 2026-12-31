## 모델 전략

정답을 스스로 검증하기 어렵고 틀리면 원인을 찾기 힘든 작업에만 Opus를 쓴다. 테스트가 정답을 잡아 주는 작업은 Sonnet, 기계적인 작업은 Haiku로 한다. 모델이 새로 나오면 같은 등급의 최신 버전으로 바꾼다.

| 등급 | 현재 버전 | 기본 노력 정도 | 맡길 작업 |
| --- | --- | --- | --- |
| Opus | Opus 5.6 | high | 설계와 결정(grilling, 스펙, ADR), DCFR·exploitability 같은 알고리즘 핵심, 병렬화, 원인을 모르는 어려운 버그 |
| Sonnet | Sonnet 5.6 | medium | 스펙과 테스트 기준이 분명한 대부분의 구현 티켓, 코드 리뷰 |
| Haiku | Haiku 5.5 | low | CI 설정, 커밋 메시지, 이슈·라벨 정리, 문서 서식, 파일 검색 서브에이전트 |

노력 정도(effort)는 low < medium < high < xhigh < max 순으로 더 오래, 더 깊게 생각한다. 높을수록 느리고 사용량이 많다. xhigh와 max는 기본값으로 쓰지 않고, 아래 운영 규칙의 올리기 조건에서만 쓴다.

### 1단계 티켓별 모델

| 이슈 | 티켓 | 모델 | 노력 정도 | 이유 |
| --- | --- | --- | --- | --- |
| #2 | CI | Haiku | low | 정형화된 설정 파일 |
| #3 | 핸드 평가기 | Sonnet | medium | 잘 알려진 문제, 전수 집계가 정답을 잡아 줌 |
| #4 | 리버 트레이서 불릿 | Opus | high | DCFR, exploitability, 블로커 보정 쇼다운이 한꺼번에 들어가는 핵심 |
| #5 | CLI | Sonnet | low | 얇은 JSON 껍데기 |
| #6 | 레인지 문법 | Sonnet | medium | 파서, 경계 사례가 많음 |
| #7 | 리버 벳 트리 | Sonnet | medium | 규칙이 스펙에 다 적혀 있음 |
| #8 | EV·에퀴티 조회 | Sonnet | medium | #4 구조 위에서 값만 꺼냄 |
| #9 | 턴 서브게임 | Sonnet | high | 찬스 노드와 블로커가 겹쳐 실수하기 쉬움 |
| #10 | 플랍 풀이·성능 지표 | Sonnet | high | 메모리 추정과 측정이 정확해야 함 |
| #11 | 멀티스레드 | Opus | high | 병렬 버그는 재현이 어렵고 결과 일치를 보장해야 함 |
| #12 | 완료 확인 | 사람 + Sonnet | low | 측정과 비교는 사람, 문서 정리만 Sonnet |

### 운영 규칙

- 티켓을 시작하기 전에, 현재 세션의 모델이나 노력 정도가 표와 다르면 먼저 바꾸도록 안내한다.
- 막혔을 때는 노력 정도를 먼저 한 단계 올리고, 그래도 안 되면 모델을 올린다.
  - Sonnet으로 같은 테스트 실패를 두 번 넘기지 못하면 노력 정도를 한 단계 올린다.
  - 그래도 넘기지 못하면 Opus(high)로 올리고 `/diagnosing-bugs`로 접근한다.
  - Opus high로도 풀리지 않는 버그에만 xhigh를 쓴다. max는 사용자가 요청할 때만 쓴다.
- 표에 없는 새 티켓은 위 등급 기준으로 판단해, 시작할 때 어떤 모델이 맞는지 한 줄로 제안한다.

## 오래 걸리는 작업

몇 분 넘게 걸리는 계산이나 측정을 돌릴 때는, 사용자가 진행을 눈으로 볼 수 있는 실시간 화면을 함께 띄운다. 묻지 않아도 띄운다.

- 숫자만 찍는 로그로 끝내지 않는다. 브라우저 창에 저절로 갱신되는 화면을 열고 주소를 알려 준다.
- 전체 중 얼마나 했는지, 지금 무엇을 하는지, 남은 시간, 최근 로그를 보여 준다. 하나씩 끝날 때마다 칸이 차는 그림처럼 움직임이 보이면 좋다.
- 화면에 멈추기와 이어서 하기 버튼을 둔다.
- 화면은 로그나 결과 파일을 읽기만 해서, 계산의 속도와 결과에 영향을 주지 않게 한다.

## Agent skills

### Issue tracker

이슈와 스펙은 GitHub Issues로 관리하며 `gh` CLI를 사용합니다. See `docs/agents/issue-tracker.md`.

### Triage labels

기본 라벨 다섯 개(`needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`)를 그대로 씁니다. See `docs/agents/triage-labels.md`.

### Domain docs

단일 컨텍스트: 루트의 `GLOSSARY.md`와 `docs/adr/`. See `docs/agents/domain.md`.
