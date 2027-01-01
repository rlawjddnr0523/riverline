"use strict";
// 여러 명이 앉은 테이블의 자리와 차례. 연습 화면(`table.js`)과 기록 화면(`records.js`)이 함께 쓴다.

/** 플랍 전에 행동하는 순서대로 적은 자리. 사람이 적으면 앞에서부터 빠진다. */
const SEAT_NAMES = {
  utg: "UTG", utg1: "UTG+1", utg2: "UTG+2", lj: "LJ", hj: "HJ", co: "CO", btn: "BTN", sb: "SB", bb: "BB",
};
const seatsOf = (players) => Object.keys(SEAT_NAMES).slice(-players);

/**
 * `path`까지의 행동을 자리마다 나눈 것. `seats`는 `{ name, put, most, last }`(건 칩, 걸 수 있는 칩, 마지막 행동)이고,
 * `log`는 차례대로 `{ name, step }`, `now`는 이제 고를 자리의 번호다. 앤티는 BB가 따로 내므로 BB는 그만큼 적게 건다.
 */
function replay({ players, stack, ante = 0 }, path) {
  const seats = seatsOf(players).map((name) => (
    { name, put: { sb: 0.5, bb: 1 }[name] ?? 0, most: name === "bb" ? stack - ante : stack, last: null }
  ));
  const log = [];
  let now = 0;
  for (const step of stepsOf(path)) {
    const seat = seats[now];
    if (step === "allin") seat.put = seat.most;
    else if (step.startsWith("raise")) seat.put = parseFloat(step.slice(5));
    else if (step === "call" || step === "limp") seat.put = Math.min(seat.most, Math.max(...seats.map(({ put }) => put)));
    seat.last = step;
    log.push({ name: seat.name, step });
    do now = (now + 1) % players; while (seats[now].last === "fold" || seats[now].put === seats[now].most);
  }
  return { seats, log, now };
}

/** 폴드하지 않은 행동들. `["HJ 올인", "CO 콜"]`처럼 적는다. */
const entriesOf = (log) => log.filter(({ step }) => step !== "fold")
  .map(({ name, step }) => `${SEAT_NAMES[name]} ${preflopLabel(step)}`);

/** 누가 어떤 상황에서 고르는지 한마디로 적는다. 적지 않은 사람은 모두 폴드한 것이다. */
function situationName(table, path) {
  const { seats, log, now } = replay(table, path);
  const entries = entriesOf(log);
  const before = entries.length ? `${entries.join(" → ")} 다음` : log.length ? "앞이 모두 폴드했을 때" : "맨 처음";
  return `${before} ${SEAT_NAMES[seats[now].name]}의 선택`;
}

/** 그 상황만 연습하는 주소. */
const tableAddress = ({ players, stack, ante, path }) => `table#${players}-${stack}${ante ? `-${ante}` : ""}:${path}`;
