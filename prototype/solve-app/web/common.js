"use strict";
// 화면 여러 곳에서 함께 쓰는 값과 함수. 가장 먼저 읽힌다.

const RANKS = "AKQJT98765432";
const SUITS = { s: "♠", h: "♥", d: "♦", c: "♣" };
/** 두 행동의 손익 차이가 이보다 작으면 어느 쪽이든 비슷하다고 알린다. */
const SIMILAR_BB = 0.03;
/** 이보다 드문 상황의 표에는 덜 믿을 만하다고 적고, 문제로 내지 않는다. */
const RARE_REACH = 0.001;
/** 가장 자주 오는 패와 비교해 이보다 드물면 빈 칸으로 둔다. */
const EMPTY_SHARE = 0.01;
/** 손해가 팟의 이 비율을 넘으면 큰 손해라고 한다. */
const LARGE_LOSS = 0.05;

const $ = (id) => document.getElementById(id);
const join = (path, step) => (path ? path + "/" + step : step);
const stepsOf = (path) => (path ? path.split("/") : []);
const sleep = (milliseconds) => new Promise((resolve) => setTimeout(resolve, milliseconds));

const bb = (value) => `${Number(value.toFixed(1))}bb`;
const percent = (value) => (value > 0 && value < 0.01 ? "1% 미만" : Math.round(100 * value) + "%");
const signed = (value) => (value < -0.004 ? "−" : "") + Math.abs(value).toFixed(2);

function element(tag, className, text) {
  const made = document.createElement(tag);
  if (className) made.className = className;
  if (text !== undefined) made.textContent = text;
  return made;
}

/** 서버에 묻는다. 거절당하면 까닭을 적은 오류를 던진다. */
async function ask(path, body) {
  const options = body === undefined ? {} : {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  };
  let reply;
  try {
    reply = await fetch("api/" + path, options);
  } catch {
    throw new Error("계산 프로그램이 응답하지 않습니다. 프로그램이 켜져 있는지 확인해 주세요.");
  }
  const answer = await reply.json();
  if (!reply.ok) throw new Error(answer.error || "요청을 처리하지 못했습니다.");
  return answer;
}

/** 받은 플랍 전 표의 약속. 열쇠는 스택이다. */
const tables = {};

/** 스택의 플랍 전 표. 한 번 받으면 다시 묻지 않는다. */
function tableAt(stack) {
  return (tables[stack] ??= ask(`preflop?stack=${stack}`).catch((error) => {
    delete tables[stack];
    throw error;
  }));
}

/** 받침이 있으면 앞의 조사, 없으면 뒤의 조사를 붙인다. */
const josa = (word, [closed, open]) => word + ((word.charCodeAt(word.length - 1) - 0xac00) % 28 ? closed : open);
const comboCount = (name) => (name.length === 2 ? 6 : name[2] === "s" ? 4 : 12);

/** 플랍 전 행동의 이름. */
function preflopLabel(action) {
  const names = { fold: "폴드", limp: "림프", check: "체크", call: "콜", allin: "올인" };
  return names[action] ?? `${action.slice(5)}로 레이즈`;
}

/** 두 장의 시작 패 종류. `Ah5h`는 `A5s`다. */
const className = (combo) => {
  const [a, b] = [combo[0], combo[2]];
  const [high, low] = RANKS.indexOf(a) <= RANKS.indexOf(b) ? [a, b] : [b, a];
  return high + low + (high === low ? "" : combo[1] === combo[3] ? "s" : "o");
};

/** 무게에 비례해 하나를 고른다. */
function pick(items, weightOf) {
  const weights = items.map(weightOf);
  let left = Math.random() * weights.reduce((sum, weight) => sum + weight, 0);
  return items[weights.findIndex((weight) => (left -= weight) < 0)] ?? items.at(-1);
}

/** 시작 패 한 종류에서 무늬를 아무거나 고른 두 장. */
function dealt(name) {
  const suits = Object.keys(SUITS);
  const first = pick(suits, () => 1);
  const second = name[2] === "s" ? first : pick(suits.filter((suit) => suit !== first), () => 1);
  return name[0] + first + name[1] + second;
}

function card(name, tag = "span") {
  const made = element(tag, `card ${name[1]}`, `${name[0]}${SUITS[name[1]]}`);
  made.setAttribute("aria-label", name);
  return made;
}

const cardsOf = (hand) => [card(hand.slice(0, 2)), card(hand.slice(2))];

/** `[글, 할 일]`마다 단추 하나. 첫 단추를 눈에 띄게 한다. */
function buttons(...pairs) {
  const row = element("p", "buttons");
  pairs.forEach(([text, action], index) => {
    const button = element("button", index === 0 ? "primary" : "", text);
    button.type = "button";
    button.onclick = action;
    row.append(button);
  });
  return row;
}

/** 한 번 더 눌러야 `action`을 하는 단추. 잠시 뒤에 처음으로 돌아간다. */
function sureButton(text, sure, action) {
  const button = element("button", "", text);
  button.type = "button";
  button.onclick = () => {
    if (button.textContent === sure) {
      action();
    } else {
      button.textContent = sure;
      setTimeout(() => { button.textContent = text; }, 4000);
    }
  };
  return button;
}

/** 행동의 색. */
function kind(action) {
  if (action === "fold") return "fold";
  if (action === "allin") return "allin";
  if (action.startsWith("raise")) return "raise";
  if (action.startsWith("bet")) return Number(action.slice(3)) > 60 ? "big" : "raise";
  return "passive";
}

/** 행동 하나를 적은 줄. `onclick`이 없으면 누를 수 없다. */
function actionRow(action, name, value, note, onclick) {
  const row = element(onclick ? "button" : "div", "action");
  if (onclick) {
    row.type = "button";
    row.onclick = onclick;
  }
  row.append(
    element("span", `dot ${kind(action)}`),
    element("span", "label", name),
    element("b", "", value),
    element("span", "next", note),
  );
  return row;
}

/** 지금까지의 행동을 되짚는 단추들. `places`는 `[글, 경로]`이고, 누르면 `go(경로)`를 한다. */
function showPath(nav, places, current, go) {
  nav.replaceChildren(...places.flatMap(([text, path], index) => {
    const button = element("button", "", text);
    button.type = "button";
    button.disabled = path === current;
    button.onclick = () => go(path);
    return index === 0 ? [button] : [element("span", "", "→"), button];
  }));
}

/**
 * 시작 패 169가지의 표. `cellOf(이름)`은 칸을 채울 높이 `height`(0~1), `actions`의 순서대로 적은 비율
 * `frequencies`, 눌렀을 때 할 일 `onclick`이고, 비워 둘 칸이면 `null`이다. `names`는 행동의 이름이다.
 */
function handMatrix(actions, names, selected, cellOf) {
  const matrix = element("div", "matrix");
  for (let row = 0; row < 13; row++) {
    for (let column = 0; column < 13; column++) {
      const [high, low] = [RANKS[Math.min(row, column)], RANKS[Math.max(row, column)]];
      const name = high + low + (row === column ? "" : column > row ? "s" : "o");
      const shown = cellOf(name);
      const cell = element(shown ? "button" : "div", shown ? "cell" : "cell empty");
      if (shown) {
        cell.type = "button";
        cell.setAttribute("aria-pressed", name === selected);
        const summary = names.map((text, index) => [text, shown.frequencies[index]])
          .filter(([, frequency]) => frequency >= 0.005)
          .map(([text, frequency]) => `${text} ${percent(frequency)}`);
        cell.title = `${name}: ${summary.join(", ")}`;
        cell.setAttribute("aria-label", cell.title);
        const bars = element("div", "bars");
        bars.style.height = `${100 * shown.height}%`;
        actions.forEach((action, index) => {
          const bar = element("div", kind(action));
          bar.style.width = `${100 * shown.frequencies[index]}%`;
          bars.append(bar);
        });
        cell.append(bars);
        cell.onclick = shown.onclick;
      }
      cell.append(element("span", "name", name));
      matrix.append(cell);
    }
  }
  return matrix;
}

/** 행동마다 전략이 고르는 비율과 손익을 적은 표. `chosen`은 내가 고른 행동의 번호다. 모르는 값은 `null`이다. */
function choiceTable(names, frequencies, evs, evTitle, chosen) {
  const table = element("table");
  const head = element("tr");
  for (const text of ["행동", "전략이 고르는 비율", evTitle]) head.append(element("th", "", text));
  const thead = element("thead");
  thead.append(head);
  const best = Math.max(...evs.map((ev) => ev ?? -Infinity));
  const body = element("tbody");
  names.forEach((name, index) => {
    const row = element("tr", index === chosen ? "chosen" : "");
    const ev = evs[index];
    row.append(
      element("th", "", name + (index === chosen ? " (내 선택)" : "")),
      element("td", "", frequencies ? percent(frequencies[index]) : "모름"),
      element("td", ev !== null && ev === best ? "best" : "", ev === null ? "모름" : `${signed(ev)}bb`),
    );
    body.append(row);
  });
  table.append(thead, body);
  return table;
}

// ───────── 채점 ─────────

const isKnown = (evs) => Boolean(evs) && evs.every((ev) => ev !== null);
/** 무엇을 고르는지가 중요한 자리인지. 어느 쪽을 골라도 비슷하면 채점해도 실력을 알 수 없다. */
const matters = (evs) => isKnown(evs) && Math.max(...evs) - Math.min(...evs) > SIMILAR_BB;

/** 가장 좋은 행동보다 평균 몇 bb를 덜 버는지. 채점하지 않을 자리면 `null`이다. */
const lossOf = (evs, index) => (matters(evs) ? Math.max(...evs) - evs[index] : null);

function verdictOf(evs, index, pot) {
  const loss = lossOf(evs, index);
  if (!isKnown(evs)) return "이 결정은 손익을 알 수 없어 채점하지 않습니다.";
  if (loss === null) return "어느 쪽을 골라도 손익이 비슷한 자리라 채점하지 않습니다.";
  if (loss <= SIMILAR_BB) return "좋은 선택입니다.";
  const size = loss <= LARGE_LOSS * pot ? "조금 아쉬운" : "손해가 큰";
  return `${size} 선택입니다. 가장 좋은 행동보다 평균 ${loss.toFixed(2)}bb를 덜 법니다.`;
}

/** 기록에서 `isHere(자리)`인 문제 가운데 마지막으로 풀었을 때 틀린 것. `[{ path, name }]`이다. */
function missedIn(records, isHere) {
  const last = new Map();
  for (const { place, hand, loss } of records) {
    if (!isHere(place)) continue;
    const name = className(hand);
    last.set(`${place.path} ${name}`, { path: place.path, name, loss });
  }
  return [...last.values()].filter(({ loss }) => loss > SIMILAR_BB);
}

const newScore = () => ({ count: 0, good: 0, total: 0, mistakes: [] });

/** `mistake`는 아쉬웠던 결정으로 보여 줄 것이다. */
function addScore(score, loss, mistake) {
  if (loss === null) return;
  score.count += 1;
  score.total += loss;
  if (loss <= SIMILAR_BB) score.good += 1;
  else score.mistakes.push({ ...mistake, loss });
}

function scoreText({ count, good, total }) {
  return `지금까지 결정 ${count}번 중 ${good}번이 좋은 선택이었습니다. `
    + (total / count < 0.005 ? "손해는 거의 없습니다." : `결정 한 번에 평균 ${(total / count).toFixed(2)}bb를 손해 봤습니다.`);
}

/** 손해가 컸던 결정부터 다섯 개. `show(결정)`은 그 자리의 전략을 보여 준다. */
function mistakeRows({ mistakes }, show) {
  const worst = [...mistakes].sort((a, b) => b.loss - a.loss).slice(0, 5);
  return worst.map((mistake) => {
    const row = element("li");
    const text = element("span", "what");
    text.append(...cardsOf(mistake.hand), ` ${mistake.action}`, element("small", "", `평균 ${mistake.loss.toFixed(2)}bb 손해`));
    const button = element("button", "", "전략 보기");
    button.type = "button";
    button.onclick = () => show(mistake);
    row.append(text, button);
    return row;
  });
}
