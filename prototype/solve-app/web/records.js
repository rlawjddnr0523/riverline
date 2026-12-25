"use strict";
// 연습에서 내린 결정을 적어 두고, 어떤 상황에서 약한지 보여 주는 화면. `app.js`보다 먼저 읽히므로, 여기서는 함수와
// 값만 정하고 화면은 건드리지 않는다.

/** 지금까지의 결정. 오래된 것부터다. 켤 때 한 번 받고, 그 뒤로는 여기에도 함께 더한다. */
let records = [];
/** 기록을 읽거나 적지 못한 까닭. */
let recordProblem = "";
/** 화면에 적을 상황과 날짜의 수. */
const MOST_PLACES = 10;
const MOST_DAYS = 7;

async function loadRecords() {
  try {
    records = await ask("records");
  } catch (error) {
    recordProblem = `기록을 읽지 못했습니다: ${error.message}`;
  }
}

/** 결정 하나를 적는다. 채점하지 않은 결정은 적지 않는다. 파일에 적지 못해도 연습은 이어 간다. */
function remember(place, hand, action, loss) {
  if (loss === null) return;
  const record = { at: Math.floor(Date.now() / 1000), place, hand, action, loss: Number(loss.toFixed(4)) };
  records.push(record);
  ask("record", record).catch((error) => { recordProblem = `연습한 것을 저장하지 못했습니다: ${error.message}`; });
}

/** `stack`의 플랍 전 문제 가운데 마지막으로 풀었을 때 틀린 것. `[{ path, name }]`이다. */
function missedAt(stack) {
  const last = new Map();
  for (const { place, hand, loss } of records) {
    if (place.kind !== "preflop" || place.stack !== stack) continue;
    const name = className(hand);
    last.set(`${place.path} ${name}`, { path: place.path, name, loss });
  }
  return [...last.values()].filter(({ loss }) => loss > SIMILAR_BB);
}

function placeName(place) {
  if (place.kind === "preflop") return `${place.stack}bb 플랍 전, ${pathName(place.path)}`;
  const cards = place.board.length / 2 + stepsOf(place.path).filter((step) => step.includes(":")).length;
  return `${["플랍", "턴", "리버"][cards - 3]}, ${place.facing ? "상대가 걸었을 때" : "먼저 걸지 정할 때"}`;
}

/** 이름이 같은 결정끼리 모아 센다. 처음 나온 차례대로다. */
function groupRecords(nameOf) {
  const groups = new Map();
  for (const record of records) {
    const name = nameOf(record);
    if (!groups.has(name)) groups.set(name, { name, place: record.place, score: newScore() });
    addScore(groups.get(name).score, record.loss);
  }
  return [...groups.values()];
}

function renderRecords() {
  $("recordProblem").textContent = recordProblem;
  $("recordsEmpty").hidden = records.length > 0;
  $("recordsBody").hidden = records.length === 0;
  if (records.length === 0) return;
  const solved = stacks.filter(({ guessed }) => !guessed).map(({ stack }) => stack);

  const places = groupRecords(({ place }) => placeName(place))
    .filter(({ score }) => score.total / score.count >= 0.005)
    .sort((a, b) => b.score.total - a.score.total)
    .slice(0, MOST_PLACES);
  $("weakest").replaceChildren(...places.map(({ name, place, score }) => {
    const again = place.kind === "preflop" && solved.includes(place.stack);
    return recordRow(name, score, again && (() => practiceAt(place.stack, "here", place.path)));
  }));
  $("weakestNote").textContent = places.length === 0
    ? "아직 손해를 본 상황이 거의 없습니다."
    : "지금까지 본 손해를 모두 더해 큰 것부터 적었습니다. 자주 오는 상황일수록 위로 올라옵니다.";

  const today = dayName(new Date());
  const days = groupRecords(({ at }) => dayName(new Date(1000 * at))).slice(-MOST_DAYS).reverse();
  $("days").replaceChildren(...days.map(({ name, score }) => recordRow(name === today ? "오늘" : name, score)));

  const retries = solved.map((stack) => [stack, missedAt(stack).length]).filter(([, count]) => count > 0);
  $("retries").replaceChildren(...(retries.length === 0
    ? [element("p", "note", "플랍 전 문제 가운데 틀린 채로 남은 것이 없습니다.")]
    : [
      buttons(...retries.map(([stack, count]) => [`${stack}bb에서 틀린 ${count}문제`, () => practiceAt(stack, "missed")])),
      element("p", "note", "맞히면 목록에서 빠집니다."),
    ]));
  $("forget").replaceChildren(sureButton("기록 지우기", "정말 모두 지울까요?", async () => {
    try {
      records = await ask("forget", {});
      recordProblem = "";
    } catch (error) {
      recordProblem = `기록을 지우지 못했습니다: ${error.message}`;
    }
    renderRecords();
  }));
}

const dayName = (date) => date.toLocaleDateString("ko-KR", { month: "long", day: "numeric", weekday: "short" });

function recordRow(name, { count, good, total }, again) {
  const row = element("li");
  const what = element("span", "what", name);
  what.append(element("small", "", `결정 ${count}번 중 ${good}번이 좋은 선택, `
    + (total / count < 0.005 ? "손해는 거의 없음" : `한 번에 평균 ${(total / count).toFixed(2)}bb 손해`)));
  row.append(what);
  if (again) {
    const button = element("button", "", "연습하기");
    button.type = "button";
    button.onclick = again;
    row.append(button);
  }
  return row;
}
