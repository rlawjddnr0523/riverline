"use strict";
// 여러 명이 앉은 테이블에서 플랍 전에 무엇을 할지 맞혀 보고, 표를 보는 화면. 표와 함께 파일 하나로 묶어 서버 없이
// 열 수도 있다. 그때는 `packedCharts`에 표가 들어 있고, 기록은 브라우저에 남긴다.

const packed = window.packedCharts;
const STORE = "riverline-table-records";
/** 마지막으로 연 표를 브라우저에 남기는 이름. */
const LAST = "riverline-table-last";
/** 잘못 골랐을 때의 손해가 이쯤보다 작은 패를 헷갈리기 쉬운 패로 보고 더 자주 낸다(bb). */
const HARD_BB = 0.15;
/** 정답보다 이만큼까지 덜 버는 행동은 거의 맞은 것으로 친다(bb). */
const NEAR_BB = 0.1;
/** 헷갈리기 쉬운 패 위주로 낼 때도, 쉬운 패를 실제의 이 비율만큼은 섞는다. */
const EASY_SHARE = 0.02;

/** 고를 수 있는 표들. 서버에서는 내용을 고를 때 받는다. */
let charts = [];
/** 보고 있는 표와, '표 보기'에서 보는 상황과 패. */
const shown = { chart: null, path: "", hand: "AA" };
/** `question`은 지금 문제 `{ path, name, hand }`이고, `chosen`은 고른 행동의 번호다. `here`는 '이 상황만'의 경로다. */
const quiz = { on: true, question: null, chosen: null, here: null, score: newScore() };
let records = [];

// ───────── 표 읽기 ─────────

/** 결정 하나. 전략이 거의 하지 않는 행동은 손익을 알 수 없어 `evs`가 `null`이고, 문제의 선택지에서도 뺀다. */
function decisionAt(path) {
  const { chart } = shown;
  const found = chart.decisions[path];
  found.choices ??= found.actions.map((_, index) => index).filter((index) => found.evs[index]);
  return found;
}

/** 시작 패 하나의 도달 비율, 행동마다의 빈도와 손익. `only`를 주면 그 행동들만이다. */
function handAt(decision, name, only = decision.actions.map((_, index) => index)) {
  const at = shown.chart.hands.indexOf(name);
  return {
    share: decision.shares[at],
    frequencies: only.map((index) => decision.frequencies[index][at]),
    evs: only.map((index) => decision.evs[index]?.[at] ?? null),
  };
}

/** 앞에 누가 어떻게 들어왔는지로 나눈 종류. */
function kindOf(path) {
  const entries = stepsOf(path).filter((step) => step !== "fold");
  if (entries.length === 0) return "open";
  if (entries.includes("allin")) return "allin";
  return entries.some((step) => step.startsWith("raise")) ? "raise" : "limp";
}

// ───────── 문제 내기 ─────────

/** 문제로 낼 만큼 자주 오는 상황들. */
function situations() {
  const { decisions } = shown.chart;
  return Object.keys(decisions).filter((path) => decisions[path].reach >= RARE_REACH);
}

/** 잘못 고른 행동 가운데 가장 덜 아까운 것의 손해. 작을수록 헷갈리기 쉽다. */
function closest(evs) {
  const best = Math.max(...evs);
  return Math.min(...evs.map((ev) => best - ev).filter((loss) => loss > SIMILAR_BB));
}

/**
 * `paths`에서 낼 수 있는 문제들. 상황은 실제로 오는 만큼 나온다. `hard`이면 그 안에서 헷갈리기 쉬운 패를 더 자주 낸다.
 */
function questionsIn(paths, hard) {
  return paths.flatMap((path) => {
    const decision = decisionAt(path);
    const questions = shown.chart.hands.flatMap((name) => {
      const { share, evs } = handAt(decision, name, decision.choices);
      if (!matters(evs)) return [];
      return [{ path, name, weight: hard ? share * (EASY_SHARE + Math.exp(-closest(evs) / HARD_BB)) : share }];
    });
    const total = questions.reduce((sum, { weight }) => sum + weight, 0);
    return questions.map((question) => ({ ...question, weight: (decision.reach * question.weight) / total }));
  });
}

/** 같은 표인지. 예전 기록에는 앤티가 적혀 있지 않다. */
const isSame = (a, b) => a.players === b.players && a.stack === b.stack && (a.ante ?? 0) === (b.ante ?? 0);

const missed = () => missedIn(records, (place) => place.kind === "table" && isSame(place, shown.chart))
  .filter(({ path }) => shown.chart.decisions[path]);

function nextQuestion() {
  const [scope, seat] = [$("scope").value, $("seatScope").value];
  const before = quiz.question;
  const isNew = ({ path, name }) => path !== before?.path || name !== before?.name;
  let found = [];
  if (scope === "missed") {
    found = missed().map((question) => ({ ...question, weight: 1 }));
    if (found.length === 0) $("scope").value = "";
  }
  if (found.length === 0) {
    const paths = scope === "here" ? [quiz.here] : situations().filter((path) => (
      (!seat || shown.chart.decisions[path].seat === seat)
      && (!["open", "raise", "allin"].includes(scope) || kindOf(path) === scope)
    ));
    found = questionsIn(paths, $("hard").checked);
  }
  const fresh = found.filter(isNew);
  const question = pick(fresh.length ? fresh : found, ({ weight }) => weight);
  Object.assign(quiz, { chosen: null, question: question ? { ...question, hand: dealt(question.name) } : null });
  renderQuiz();
}

function choose(index) {
  const { path, name, hand } = quiz.question;
  const { players, stack, ante } = shown.chart;
  const decision = decisionAt(path);
  const loss = lossOf(handAt(decision, name, decision.choices).evs, index);
  const action = decision.actions[decision.choices[index]];
  quiz.chosen = index;
  addScore(quiz.score, loss, { path, hand, action: preflopLabel(action) });
  remember({ kind: "table", players, stack, ante, path }, hand, action, loss);
  renderQuiz();
  $("choices").querySelector("button").focus({ preventScroll: true });
}

function remember(place, hand, action, loss) {
  if (loss === null) return;
  const record = { at: Math.floor(Date.now() / 1000), place, hand, action, loss: Number(loss.toFixed(4)) };
  records.push(record);
  if (!packed) {
    ask("record", record).catch((error) => { $("tally").textContent = `연습한 것을 저장하지 못했습니다: ${error.message}`; });
    return;
  }
  try {
    localStorage.setItem(STORE, JSON.stringify(records));
  } catch {
    // 저장을 막아 둔 브라우저에서도 창을 닫을 때까지는 기억한다.
  }
}

// ───────── 문제 보여 주기 ─────────

/** 나를 맨 아래에 두고 시계 방향으로 앉힌 테이블. 내 패는 가운데에 놓는다. */
function renderFelt({ seats, now }, hand) {
  const { ante } = shown.chart;
  const pot = seats.reduce((sum, { put }) => sum + put, ante);
  const middle = element("div", "middle");
  const cards = element("div", "mine");
  cards.append(...cardsOf(hand));
  middle.append(element("span", "", `팟 ${bb(pot)}${ante ? ` (앤티 ${bb(ante)})` : ""}`), cards);
  $("felt").replaceChildren(middle, ...seats.map(({ name, put, last }, index) => {
    const isMe = index === now;
    const state = isMe ? "me" : last === "fold" ? "out" : last ? "in" : "";
    const seat = element("div", `seat ${state}${last === "allin" ? " shove" : ""}`);
    const angle = Math.PI / 2 + (2 * Math.PI * (index - now)) / seats.length;
    seat.style.left = `${50 + 41 * Math.cos(angle)}%`;
    seat.style.top = `${50 + 39 * Math.sin(angle)}%`;
    const chips = put > 0 && last !== "fold" && last !== "allin" ? ` ${bb(put)}` : "";
    const said = isMe ? "나" : last === "fold" ? "폴드" : last === "allin" ? "올인" : last === "call" ? "콜" : last ? "" : put ? "" : "대기";
    seat.append(element("b", "", SEAT_NAMES[name]), element("small", "", `${said}${chips}`.trim()));
    if (name === "btn") seat.append(element("i", "dealer", "D"));
    return seat;
  }));
}

/** 내 차례까지 있었던 일을 문장으로 적는다. */
function storyOf({ seats, log, now }) {
  const entries = entriesOf(log);
  const waiting = seats.filter(({ last }, index) => last === null && index !== now).length;
  const me = `내 자리는 ${SEAT_NAMES[seats[now].name]}이고, ${waiting ? `뒤에 ${waiting}명이 남았습니다` : "뒤에 남은 사람은 없습니다"}.`;
  if (entries.length) return `${me} ${entries.join(" → ")}, 나머지 앞사람은 폴드했습니다.`;
  if (log.length === 0) return `${me} 내가 맨 먼저 고릅니다.`;
  return `${me} 앞의 ${log.length}명은 ${log.length > 1 ? "모두 " : ""}폴드했습니다.`;
}

function meaning(action, { seats, now }) {
  const most = Math.max(...seats.map(({ put }) => put));
  const left = bb(Math.min(most, seats[now].most) - seats[now].put);
  return {
    fold: "패를 버립니다",
    limp: `${left}만 더 내고 들어갑니다`,
    check: "칩을 더 내지 않고 넘깁니다",
    call: `${left}를 더 내고 맞춥니다`,
    allin: "가진 칩을 전부 겁니다",
  }[action] ?? "칩을 더 걸어 상대에게 되묻습니다";
}

/** 고른 것이 좋았는지와 정답. 손익이 비슷한 행동이 여럿이면 모두 정답이다. */
function verdict(names, evs, chosen) {
  const best = Math.max(...evs);
  const right = names.filter((_, index) => best - evs[index] <= SIMILAR_BB);
  const loss = best - evs[chosen];
  const answer = `${right.map((name, index) => (index < right.length - 1 ? josa(name, ["이나", "나"]) : name)).join(" ")}입니다`;
  if (loss > SIMILAR_BB) {
    const start = loss <= NEAR_BB ? "거의 맞았습니다" : "아쉽습니다";
    return `${start}. 정답은 ${answer}. ${josa(names[chosen], ["은", "는"])} 평균 ${loss.toFixed(2)}bb를 덜 법니다.`;
  }
  return right.length > 1 ? `맞았습니다. 정답은 ${answer}. 손익이 거의 같습니다.` : "맞았습니다.";
}

const evNote = ({ ante }) => "평균 손익은 카드를 받기 전의 칩과 비교한 값입니다. 그래서 바로 폴드해도 SB는 0.5bb, "
  + (ante ? `BB는 앤티까지 ${bb(1 + ante)}를 잃습니다.` : "BB는 1bb를 잃습니다.");

function renderQuiz() {
  renderMode();
  const count = missed().length;
  $("missedOption").textContent = `틀렸던 문제만 (${count}개)`;
  $("missedOption").disabled = count === 0;
  $("picked").textContent = `문제 고르기: ${["seatScope", "scope"].map((id) => $(id).selectedOptions[0].textContent).join(", ")}`;
  $("tally").textContent = quiz.score.count > 0 ? scoreText(quiz.score) : "아직 푼 문제가 없습니다.";
  $("mistakes").replaceChildren(...mistakeRows(quiz.score, showAnswer));
  $("answer").hidden = quiz.chosen === null;
  if (!quiz.question) {
    $("felt").replaceChildren();
    $("story").textContent = "";
    $("prompt").textContent = "고른 자리에서는 그런 상황이 거의 없어 낼 문제가 없습니다. 자리나 상황을 바꿔 주세요.";
    $("choices").replaceChildren();
    return;
  }

  const { question: { path, name, hand }, chosen } = quiz;
  const decision = decisionAt(path);
  const { frequencies, evs } = handAt(decision, name, decision.choices);
  const actions = decision.choices.map((index) => decision.actions[index]);
  const names = actions.map(preflopLabel);
  const table = replay(shown.chart, path);
  renderFelt(table, hand);
  $("story").textContent = storyOf(table);
  if (chosen === null) {
    $("prompt").textContent = "무엇을 할까요?";
    $("choices").replaceChildren(...actions.map((action, index) => (
      actionRow(action, names[index], "", meaning(action, table), () => choose(index))
    )));
    return;
  }

  const loss = lossOf(evs, chosen);
  $("prompt").textContent = verdict(names, evs, chosen);
  const notes = [evNote(shown.chart)];
  const dropped = decision.actions.filter((_, index) => !decision.evs[index]).map(preflopLabel);
  if (dropped.length) notes.push(`${josa(dropped.join(", "), ["은", "는"])} 이 상황에서 아무 패로도 거의 하지 않아 선택지에서 뺐습니다.`);
  if (loss <= SIMILAR_BB && frequencies[chosen] < 0.05) {
    notes.unshift("전략이 이 패로 거의 고르지 않는 행동이지만, 손익은 가장 좋은 행동과 거의 같습니다.");
  }
  if ($("scope").value === "missed" && count === 0) {
    notes.unshift("틀렸던 문제를 모두 다시 맞혔습니다. 다음부터는 모든 상황을 섞어서 냅니다.");
  }
  $("choices").replaceChildren(
    buttons(["다음 문제", () => { nextQuestion(); $("felt").scrollIntoView({ block: "nearest" }); }], ["표에서 보기", () => showAnswer(quiz.question)]),
    choiceTable(names, frequencies, evs, "평균 손익", chosen),
    ...notes.map((text) => element("p", "note", text)),
  );
  $("answerActions").replaceChildren(...averageRows(decision));
  $("answerMatrix").replaceChildren(...matrixOf(decision, name, (other) => showAnswer({ path, name: other })));
}

/** 그 상황에서 모든 패를 통틀어 행동마다 얼마나 자주 하는지. */
const averageRows = (decision, table) => decision.actions.map((action, index) => (
  actionRow(action, preflopLabel(action), percent(decision.averages[index]), table ? meaning(action, table) : "")
));

function matrixOf(decision, selected, go) {
  const share = (name) => decision.shares[shown.chart.hands.indexOf(name)] / comboCount(name);
  const most = Math.max(...shown.chart.hands.map(share));
  return [
    handMatrix(decision.actions, decision.actions.map(preflopLabel), selected, (name) => (
      share(name) >= EMPTY_SHARE * most && {
        height: share(name) / most,
        frequencies: handAt(decision, name).frequencies,
        onclick: () => go(name),
      }
    )),
    element("p", "legend", "칸 하나가 시작 패 한 종류입니다. 위 오른쪽(s)은 두 장의 무늬가 같은 패, 아래 왼쪽(o)은 다른 패입니다. 색이 그 패로 할 행동입니다."),
  ];
}

// ───────── 표 보기 ─────────

/** 맞혀 보기를 잠시 멈추고 그 자리의 표를 보여 준다. */
function showAnswer({ path, name, hand }) {
  quiz.on = false;
  Object.assign(shown, { path, hand: name ?? className(hand) });
  renderChart();
}

/** `seat`가 고르는 상황들. 자주 오는 것부터다. */
function situationsOf(seat) {
  const { decisions } = shown.chart;
  return Object.keys(decisions).filter((path) => decisions[path].seat === seat)
    .sort((a, b) => decisions[b].reach - decisions[a].reach);
}

/** 그 상황이 얼마나 자주 오는지. */
function often(reach) {
  if (reach > 0.995) return "판마다 옵니다";
  if (reach >= 0.01) return `100판에 ${Math.round(100 * reach)}번쯤 옵니다`;
  return reach >= RARE_REACH ? `1,000판에 ${Math.round(1000 * reach)}번쯤 옵니다` : "1,000판에 한 번도 오지 않습니다";
}

function renderChart() {
  renderMode();
  const { chart, path, hand } = shown;
  const decision = decisionAt(path);
  const table = replay(chart, path);
  $("seatButtons").replaceChildren(...seatsOf(chart.players).map((seat) => {
    const button = element("button", "", SEAT_NAMES[seat]);
    button.type = "button";
    button.setAttribute("aria-pressed", seat === decision.seat);
    button.onclick = () => { shown.path = situationsOf(seat)[0]; renderChart(); };
    return button;
  }));
  const groups = { open: "앞이 모두 폴드했을 때", raise: "누가 레이즈했을 때", allin: "누가 올인했을 때", limp: "SB가 림프했을 때" };
  const paths = situationsOf(decision.seat);
  $("situation").replaceChildren(...Object.entries(groups).flatMap(([type, title]) => {
    const inside = paths.filter((other) => kindOf(other) === type);
    if (inside.length === 0) return [];
    const group = element("optgroup");
    group.label = title;
    group.append(...inside.map((other) => {
      const entries = entriesOf(replay(chart, other).log);
      const option = element("option", "", entries.join(" → ") || "앞에서 아무도 들어오지 않음");
      option.value = other;
      return option;
    }));
    return [group];
  }));
  $("situation").value = path;
  $("chartQuestion").textContent = `${storyOf(table)} 이 상황은 ${often(decision.reach)}.`;
  $("chartMatrix").replaceChildren(...matrixOf(decision, hand, (name) => { shown.hand = name; renderChart(); }));
  $("chartActions").replaceChildren(...averageRows(decision, table));

  const { frequencies, evs } = handAt(decision, hand);
  const names = decision.actions.map(preflopLabel);
  const best = Math.max(...evs.map((ev) => ev ?? -Infinity));
  const close = names.filter((_, index) => evs[index] !== null && best - evs[index] <= SIMILAR_BB);
  $("chartHandTitle").textContent = `${hand}를 받았다면`;
  $("chartHand").replaceChildren(
    choiceTable(names, frequencies, evs, "평균 손익"),
    element("p", "note", close.length > 1
      ? `${josa(close.join(", "), ["은", "는"])} 손익 차이가 ${SIMILAR_BB}bb 이하라 어느 쪽을 골라도 비슷합니다.`
      : `${josa(close[0], ["이", "가"])} 가장 낫습니다.`),
    ...(evs.includes(null) ? [element("p", "note", "아무 패로도 거의 하지 않는 행동은 손익을 알 수 없어 '모름'으로 적습니다.")] : []),
    element("p", "note", evNote(chart)),
  );
  $("practiceHere").disabled = decision.reach < RARE_REACH;
}

// ───────── 시작 ─────────

function renderMode() {
  $("quizBox").hidden = !quiz.on;
  $("chartBox").hidden = quiz.on;
  $("toQuiz").setAttribute("aria-pressed", quiz.on && !calc.open);
  $("toChart").setAttribute("aria-pressed", !quiz.on && !calc.open);
}

/** `path`의 상황만 묻는다. */
function practiceOnly(path) {
  Object.assign(quiz, { on: true, here: path });
  $("hereOption").hidden = false;
  $("hereOption").textContent = `이 상황만: ${situationName(shown.chart, path)}`;
  $("scope").value = "here";
  nextQuestion();
}

/** 두 종류의 게임. 앤티가 있는 표는 올인과 폴드만 다룬다. */
const GAMES = [["앤티 없음", (chart) => !chart.ante], ["앤티 있음", (chart) => chart.ante > 0]];

/** 표를 고르는 단추. */
function chartButton(text, pressed, chart) {
  const button = element("button", "", text);
  button.type = "button";
  button.setAttribute("aria-pressed", pressed);
  button.onclick = () => openTable(chart);
  return button;
}

async function showTable(wanted, path) {
  const entry = charts.find((chart) => isSame(chart, wanted)) ?? charts[0];
  entry.decisions ?? Object.assign(entry, await ask(`chart?players=${entry.players}&stack=${entry.stack}&ante=${entry.ante}`));
  const changed = shown.chart !== entry;
  shown.chart = entry;
  const { players, stack, ante } = entry;
  try {
    localStorage.setItem(LAST, JSON.stringify({ players, stack, ante }));
  } catch {
    // 저장을 막아 둔 브라우저에서는 늘 첫 표로 연다.
  }
  const games = GAMES.map(([name, has]) => [name, charts.filter(has)]).filter(([, inside]) => inside.length > 0);
  $("games").hidden = games.length < 2;
  $("games").replaceChildren(...games.map(([name, inside]) => {
    const gap = (chart) => Math.abs(chart.stack - stack);
    return chartButton(name, inside.includes(entry), inside.reduce((a, b) => (gap(b) < gap(a) ? b : a)));
  }));
  const [, same] = games.find(([, inside]) => inside.includes(entry));
  $("stacks").replaceChildren(...same.map((chart) => chartButton(`${chart.stack}bb`, chart === entry, chart)));
  $("about").textContent = `${players}명이 모두 빅 블라인드 ${stack}개(${stack}bb)를 가졌을 때, 첫 카드 두 장으로 ${ante ? "올인할지 폴드할지" : "무엇을 할지"} 연습합니다.`;
  $("anteLimit").textContent = ante
    ? `모두가 똑같은 칩을 가졌고, BB가 앤티 ${bb(ante)}를 한 번에 내는 게임의 답입니다. 칩은 블라인드와 앤티를 내기 전에 셉니다.`
    : "모두가 똑같은 칩을 가졌고 앤티(모두가 조금씩 미리 내는 칩)가 없는 게임의 답입니다. 앤티가 있으면 이보다 더 많은 패로 들어가는 것이 맞습니다.";
  $("allInLimit").hidden = !ante;
  $("raiseOption").hidden = $("raiseOption").disabled = Boolean(ante);
  if (ante && $("scope").value === "raise") $("scope").value = "";
  const gain = entry.gain < 0.001 ? "0.001bb도 더 벌지 못합니다" : `${entry.gain?.toFixed(3)}bb보다 더 벌지 못합니다`;
  $("quality").textContent = !entry.converged ? "계산이 정한 기준까지 안정되지 않아 최종 답이 아닙니다."
    : entry.gain === null ? "안정된 표이지만, 더 많은 플랍으로 하는 마지막 확인이 남아 있습니다."
    : `riverline이 직접 계산한 표입니다. 한 사람이 혼자 전략을 바꿔도 한 판에 평균 ${gain}.`;
  if (!entry.decisions[shown.path]) shown.path = "";
  if (changed) {
    quiz.here = null;
    $("hereOption").hidden = true;
    if ($("scope").value === "here") $("scope").value = "";
  }
  $("body").hidden = false;
  if (path !== undefined && entry.decisions[path]?.reach >= RARE_REACH) practiceOnly(path);
  else if (quiz.on) nextQuestion();
  else renderChart();
}

const openTable = (...chosen) => showTable(...chosen).catch((error) => { $("about").textContent = error.message; });

/** 주소에 적힌 표와 상황을 연다. */
function openAddress() {
  const [, players, stack, ante, path] = decodeURIComponent(location.hash)
    .match(/^#(\d+)-([\d.]+)(?:-([\d.]+))?:(.*)$/) ?? [];
  if (players) {
    openCalc(false);
    return openTable({ players: Number(players), stack: Number(stack), ante: Number(ante ?? 0) }, path);
  }
  let last = null;
  try {
    last = JSON.parse(localStorage.getItem(LAST));
  } catch {
    // 남긴 것이 없거나 읽을 수 없으면 첫 표를 연다.
  }
  return openTable(last ?? charts[0]);
}

async function begin() {
  if (packed) {
    charts = packed;
    $("tabs").hidden = true;
    try {
      records = JSON.parse(localStorage.getItem(STORE)) ?? [];
    } catch {
      records = [];
    }
  } else {
    [charts, records] = await Promise.all([ask("charts"), ask("records")]);
  }
  // 앤티를 적지 않은 표는 앤티가 없는 것이다.
  for (const chart of charts) chart.ante ??= 0;
  if (charts.length === 0) {
    $("about").textContent = "연습할 표가 없습니다. 앱 폴더의 charts에 표 파일을 넣고 프로그램을 다시 켜 주세요.";
    return;
  }
  $("seatScope").replaceChildren(...["", ...seatsOf(charts[0].players)].map((seat) => {
    const option = element("option", "", SEAT_NAMES[seat] ?? "모든 자리");
    option.value = seat;
    return option;
  }));
  $("toQuiz").onclick = () => {
    openCalc(false);
    quiz.on = true;
    if (quiz.question) renderQuiz();
    else nextQuestion();
  };
  $("toChart").onclick = () => {
    openCalc(false);
    showAnswer(quiz.question ?? { path: shown.path, name: shown.hand });
  };
  beginCalc();
  $("toCalc").onclick = () => { openCalc(true); renderMode(); };
  for (const id of ["scope", "seatScope", "hard"]) $(id).onchange = nextQuestion;
  $("situation").onchange = () => { shown.path = $("situation").value; renderChart(); };
  $("practiceHere").onclick = () => practiceOnly(shown.path);
  addEventListener("hashchange", openAddress);
  await openAddress();
  openCalc(calc.open);
  renderMode();
}
begin().catch((error) => { $("about").textContent = error.message; });
