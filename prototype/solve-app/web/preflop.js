"use strict";
// 플랍 전의 표를 보고, 시작 패마다 무엇을 할지 맞혀 보는 화면. `app.js`보다 먼저 읽히므로, 여기서는 함수와 값만
// 정하고 화면은 건드리지 않는다. SB가 먼저 하고 번갈아 하므로, 경로의 길이가 짝수면 SB의 차례다.

/** 이보다 드문 상황의 표에는 덜 믿을 만하다고 적고, 문제로 내지 않는다. */
const RARE_REACH = 0.001;
const SEATS = ["SB(0.5bb를 먼저 낸 쪽)", "BB(1bb를 먼저 낸 쪽)"];

/** 보고 있는 표. 아직 받지 못했으면 `table`이 `null`이다. */
const chart = { stack: 0, table: null, path: "", hand: "AA" };
/** 맞혀 보기. `question`은 지금 문제 `{ path, name, hand }`이고, `chosen`은 고른 행동의 번호다. */
const quiz = { on: false, question: null, chosen: null, score: newScore() };

/** 받침이 있으면 앞의 조사, 없으면 뒤의 조사를 붙인다. */
const josa = (word, [closed, open]) => word + ((word.charCodeAt(word.length - 1) - 0xac00) % 28 ? closed : open);
const comboCount = (name) => (name.length === 2 ? 6 : name[2] === "s" ? 4 : 12);

/** 정밀한 표가 있는 스택을 먼저 고른다. */
const favorite = () => (stacks.find(({ guessed }) => !guessed) ?? stacks[2]).stack;

/** `path`까지 SB와 BB가 낸 칩. */
function paid(stack, path) {
  const bets = [0.5, 1];
  stepsOf(path).forEach((step, index) => {
    const player = index % 2;
    if (step === "allin") bets[player] = stack;
    else if (step.startsWith("raise")) bets[player] = parseFloat(step.slice(5));
    else if (step === "limp" || step === "call") bets[player] = bets[1 - player];
  });
  return bets;
}

function preflopLabel(action) {
  const names = { fold: "폴드", limp: "림프", check: "체크", call: "콜", allin: "올인" };
  return names[action] ?? `${action.slice(5)}로 레이즈`;
}

function preflopMeaning(path, action) {
  const bets = paid(chart.stack, path);
  const player = stepsOf(path).length % 2;
  const short = bb(bets[1 - player] - bets[player]);
  return {
    fold: "패를 버립니다",
    limp: `${short}만 더 내고 들어갑니다`,
    check: "칩을 더 내지 않고 넘깁니다",
    call: `${short}를 더 내고 맞춥니다`,
    allin: "가진 칩을 전부 겁니다",
  }[action] ?? "칩을 더 걸어 상대에게 되묻습니다";
}

/** 되짚는 단추에 적을 `[글, 경로]`. */
function placesTo(path) {
  const places = [["시작", ""]];
  let before = "";
  stepsOf(path).forEach((step, index) => {
    before = join(before, step);
    places.push([`${index % 2 === 0 ? "SB" : "BB"} ${preflopLabel(step)}`, before]);
  });
  return places;
}

/** 누가 어떤 상황에서 고르는지 한마디로 적는다. */
function pathName(path) {
  const steps = placesTo(path).slice(1).map(([text]) => text);
  return steps.length === 0 ? "SB의 첫 선택" : `${steps.join(" → ")} 다음 ${steps.length % 2 === 0 ? "SB" : "BB"}의 선택`;
}

// ───────── 표 ─────────

function startPreflop() {
  $("quiz").onclick = () => {
    quiz.on = !quiz.on;
    if (quiz.on && !quiz.question) nextQuestion();
    else renderPreflop();
  };
  $("quizScope").onchange = nextQuestion;
  showStack(favorite());
}

async function showStack(stack) {
  Object.assign(chart, { stack, table: null });
  quiz.question = null;
  renderStacks();
  for (const part of ["chart", "quizBox", "quiz"]) $(part).hidden = true;
  $("chartNote").classList.remove("warn");
  $("chartNote").textContent = "표를 만들고 있습니다.";
  try {
    const table = await tableAt(stack);
    if (stack !== chart.stack) return;
    chart.table = table;
    if (!table.decisions[chart.path]) chart.path = "";
    if (table.guessed) quiz.on = false;
    if (quiz.on) nextQuestion();
    else renderPreflop();
  } catch (error) {
    if (stack === chart.stack) $("chartNote").textContent = error.message;
  }
}

function renderStacks() {
  $("stacks").replaceChildren(...stacks.map(({ stack, guessed }) => {
    const button = element("button", "", `${stack}bb${guessed ? " 어림" : ""}`);
    button.type = "button";
    button.setAttribute("aria-pressed", stack === chart.stack);
    button.onclick = () => showStack(stack);
    return button;
  }));
}

function renderPreflop() {
  const { guessed, converged, loss } = chart.table;
  $("chartNote").classList.toggle("warn", guessed || !converged);
  $("chartNote").textContent = guessed
    ? "플랍 이후를 승률로 어림해 급히 만든 표라 정답과 꽤 다릅니다. 10bb와 15bb에서 견주어 보니 첫 행동이 열 번에 서너 번은 달랐습니다. 둘러보는 데만 쓰세요. 잘못 배울 수 있어서 맞혀 보기도 막아 두었습니다."
    : !converged ? "플랍을 풀어서 구했지만, 계산이 정한 기준까지 안정되지 않아 최종 답이 아닙니다."
    : loss === null ? "플랍을 풀어서 구했고 안정된 표입니다. 더 많은 플랍으로 마지막 확인을 하는 일이 남아 있어, 조금 바뀔 수도 있습니다."
    : `플랍을 풀어서 구한 표입니다. 더 많은 플랍으로 확인해 보니, 상대가 플랍 전에 완벽하게 대응해도 한 판에 평균 ${loss.toFixed(3)}bb만 잃습니다.`;
  $("quiz").hidden = guessed;
  $("quiz").textContent = quiz.on ? "표로 돌아가기" : "맞혀 보기";
  $("chart").hidden = quiz.on;
  $("quizBox").hidden = !quiz.on;
  if (quiz.on) renderQuiz();
  else renderChart();
}

function goChart(path) {
  chart.path = path;
  renderChart();
}

function renderChart() {
  const { table, path } = chart;
  const decision = table.decisions[path];
  const rare = decision.reach < RARE_REACH;
  showPath($("chartPath"), placesTo(path), path, goChart);
  $("chartQuestion").textContent = `${SEATS[stepsOf(path).length % 2]}의 차례입니다. 어떤 패로 무엇을 할까요?`
    + (!path ? "" : rare ? " 1,000판에 한 번도 오지 않는 상황이라, 이 표는 다른 표보다 덜 믿을 만합니다."
      : ` 100판에 ${decision.reach < 0.01 ? "한 번도 안 되게" : `${Math.round(100 * decision.reach)}번쯤`} 오는 상황입니다.`);

  // 한 콤보마다 여기까지 올 확률. 가장 자주 오는 패를 칸 전체 높이로 본다.
  const share = (name) => decision.hands[name][0] / comboCount(name);
  const most = Math.max(...Object.keys(decision.hands).map(share));
  const names = decision.actions.map(preflopLabel);
  const matrix = handMatrix(decision.actions, names, chart.hand, (name) => share(name) >= EMPTY_SHARE * most && {
    height: share(name) / most,
    frequencies: decision.hands[name][1],
    onclick: () => { chart.hand = name; renderChart(); },
  });
  $("chartMain").replaceChildren(matrix, element("p", "legend",
    "칸 하나가 시작 패 한 종류입니다. 위 오른쪽(s)은 두 장의 무늬가 같은 패, 아래 왼쪽(o)은 다른 패입니다. 색의 너비가 그 행동을 하는 비율이고, 칸이 낮게 차 있으면 여기까지 오는 일이 드문 패입니다."));

  $("chartNotice").textContent = "";
  $("chartActions").replaceChildren(...decision.actions.map((action, index) => {
    const [text, go] = afterPreflop(join(path, action), action);
    return actionRow(action, names[index], percent(decision.frequencies[index]), `${preflopMeaning(path, action)}. ${text}`, go);
  }));
  renderChartHand(decision, names, share(chart.hand) < EMPTY_SHARE * most);
}

/** 행동 뒤에 무엇이 오는지와, 눌렀을 때 할 일. */
function afterPreflop(to, action) {
  const { decisions, flops } = chart.table;
  if (decisions[to]) return ["누르면 상대의 대답을 봅니다", () => goChart(to)];
  if (!flops[to]) return [action === "fold" ? "여기서 판이 끝납니다" : "카드를 끝까지 깔고 승부합니다"];
  const { entry, pot, reach } = flops[to];
  if (reach === null) return [`팟 ${bb(pot)}로 플랍을 봅니다. 거의 없는 일이라 풀 수는 없습니다`];
  return [`누르면 이다음의 플랍(팟 ${bb(pot)})을 풀러 갑니다`, () => {
    if (!setUp(chart.stack, entry)) {
      $("chartNotice").textContent = "지금 다른 판을 풀고 있습니다. '직접 풀기'에서 멈추거나, 다 푼 뒤에 다시 눌러 주세요.";
    }
  }];
}

function renderChartHand(decision, names, absent) {
  const [, frequencies, evs] = decision.hands[chart.hand];
  $("chartHandTitle").textContent = `${chart.hand}를 받았다면`;
  const known = evs.filter((ev) => ev !== null);
  if (known.length === 0) {
    $("chartHand").replaceChildren(element("p", "note", "상대가 이 패를 상대로 여기까지 오는 일이 없어 손익을 알 수 없습니다."));
    return;
  }
  const best = Math.max(...known);
  const close = names.filter((_, index) => evs[index] !== null && best - evs[index] <= SIMILAR_BB);
  const notes = [close.length > 1
    ? `${josa(close.join(", "), ["은", "는"])} 손익 차이가 ${SIMILAR_BB}bb 이하라 어느 쪽을 골라도 비슷합니다.`
    : `${josa(close[0], ["이", "가"])} 가장 낫습니다.`];
  if (absent) notes.push("전략대로라면 이 패로는 여기까지 거의 오지 않습니다.");
  notes.push(EV_NOTE);
  $("chartHand").replaceChildren(
    choiceTable(names, frequencies, evs, "평균 손익"),
    ...notes.map((text) => element("p", "note", text)),
  );
}

const EV_NOTE = "평균 손익은 카드를 받기 전의 칩과 비교한 값입니다. 그래서 바로 폴드해도 SB는 0.5bb, BB는 1bb를 잃습니다.";

// ───────── 맞혀 보기 ─────────

/** 무게에 비례해 하나를 고른다. */
function pick(items, weightOf) {
  const weights = items.map(weightOf);
  let left = Math.random() * weights.reduce((sum, weight) => sum + weight, 0);
  return items[weights.findIndex((weight) => (left -= weight) < 0)] ?? items.at(-1);
}

/**
 * 실제로 오는 만큼 자주 나오는 문제 하나. 어느 쪽을 골라도 비슷한 패는 내지 않는다. `only`를 주면 그 상황에서만
 * 낸다.
 */
function drawQuestion({ decisions }, only) {
  const common = Object.keys(decisions).filter((path) => decisions[path].reach >= RARE_REACH);
  const questions = (common.includes(only) ? [only] : common).flatMap((path) => (
    Object.entries(decisions[path].hands)
      .filter(([, [, , evs]]) => matters(evs))
      .map(([name, [reach]]) => ({ path, name, reach }))
  ));
  const { path, name } = pick(questions, ({ reach }) => reach);
  return askAbout(path, name);
}

/** 무늬를 아무거나 골라 문제로 만든다. */
function askAbout(path, name) {
  const suits = Object.keys(SUITS);
  const first = pick(suits, () => 1);
  const second = name[2] === "s" ? first : pick(suits.filter((suit) => suit !== first), () => 1);
  return { path, name, hand: name[0] + first + name[1] + second };
}

/** 틀렸던 문제 하나. 다른 것이 있으면 방금 푼 문제는 다시 내지 않는다. 없으면 `null`이다. */
function drawMissed() {
  const { question } = quiz;
  const missed = missedAt(chart.stack);
  const others = missed.filter(({ path, name }) => path !== question?.path || name !== question?.name);
  const found = pick(others.length > 0 ? others : missed, () => 1);
  return found ? askAbout(found.path, found.name) : null;
}

function nextQuestion() {
  const scope = $("quizScope");
  let question = scope.value === "missed" ? drawMissed() : null;
  if (!question) {
    if (scope.value === "missed") scope.value = "";
    question = drawQuestion(chart.table, scope.value === "here" ? chart.path : undefined);
  }
  Object.assign(quiz, { question, chosen: null });
  renderPreflop();
}

/** `stack`에서 맞혀 보기를 시작한다. `scope`는 낼 문제(`quizScope`의 값)이고, `path`는 보던 상황이 된다. */
function practiceAt(stack, scope, path = chart.path) {
  chart.path = path;
  $("quizScope").value = scope;
  quiz.on = true;
  location.hash = "#preflop";
  scrollTo(0, 0);
  showStack(stack);
}

function answerQuiz(index) {
  const { path, name, hand } = quiz.question;
  const { actions, hands } = chart.table.decisions[path];
  const { stack } = chart;
  const loss = lossOf(hands[name][2], index);
  quiz.chosen = index;
  addScore(quiz.score, loss, { stack, path, hand, action: preflopLabel(actions[index]) });
  remember({ kind: "preflop", stack, path }, hand, actions[index], loss);
  renderQuiz();
  $("quizChoices").querySelector("button").focus();
}

/** 맞혀 보기를 잠시 멈추고 그 자리의 표를 보여 준다. */
function showAnswer({ stack, path, hand }) {
  quiz.on = false;
  Object.assign(chart, { path, hand: className(hand) });
  if (stack === chart.stack) renderPreflop();
  else showStack(stack);
}

function renderQuiz() {
  const { question: { path, name, hand }, chosen, score } = quiz;
  const { stack, table } = chart;
  const { actions, hands } = table.decisions[path];
  const [, frequencies, evs] = hands[name];
  const names = actions.map(preflopLabel);
  const hero = stepsOf(path).length % 2;
  const bets = paid(stack, path);

  const [, here, missed] = $("quizScope").options;
  here.textContent = `보던 상황만: ${pathName(chart.path)}`;
  here.disabled = table.decisions[chart.path].reach < RARE_REACH;
  const left = missedAt(stack).length;
  missed.textContent = `틀렸던 문제만 (${left}개)`;
  missed.disabled = left === 0;
  $("quizTally").textContent = score.count > 0 ? scoreText(score)
    : "실제로 오는 만큼 자주 문제를 냅니다. 어느 쪽을 골라도 비슷한 패는 뺐습니다. 무엇을 할지 고르면 얼마나 좋은 선택이었는지 알려 드립니다.";
  $("quizRegrets").hidden = score.mistakes.length === 0;
  $("quizMistakes").replaceChildren(...mistakeRows(score, showAnswer));

  const steps = stepsOf(path).map((step, index) => `${index % 2 === hero ? "나" : "상대"} ${preflopLabel(step)}`);
  $("quizStory").textContent = `둘 다 ${stack}bb로 시작했고, 나는 ${SEATS[hero]}입니다. `
    + (steps.length ? `지금까지: ${steps.join(" → ")}` : "아직 아무도 움직이지 않았습니다.");
  $("quizHand").replaceChildren(element("span", "", "내 패"), ...cardsOf(hand));
  if (chosen === null) {
    const facing = bets[1 - hero] - bets[hero];
    $("quizPrompt").textContent = path === "" || facing <= 0 ? "내 차례입니다. 무엇을 할까요?" : `${bb(facing)}를 더 내야 따라갈 수 있습니다. 무엇을 할까요?`;
    $("quizChoices").replaceChildren(...actions.map((action, index) => (
      actionRow(action, names[index], "", preflopMeaning(path, action), () => answerQuiz(index))
    )));
    return;
  }
  const loss = lossOf(evs, chosen);
  $("quizPrompt").textContent = verdictOf(evs, chosen, bets[0] + bets[1]);
  const notes = [EV_NOTE];
  if (loss !== null && loss <= SIMILAR_BB && frequencies[chosen] < 0.05) {
    notes.unshift("전략이 이 패로 거의 고르지 않는 행동이지만, 손익은 가장 좋은 행동과 거의 같습니다.");
  }
  if ($("quizScope").value === "missed" && left === 0) {
    notes.unshift("틀렸던 문제를 모두 다시 맞혔습니다. 다음부터는 모든 상황을 섞어서 냅니다.");
  }
  $("quizChoices").replaceChildren(
    buttons(["다음 문제", nextQuestion], ["이 상황의 표 보기", () => showAnswer({ stack, path, hand })]),
    choiceTable(names, frequencies, evs, "평균 손익", chosen),
    ...notes.map((text) => element("p", "note", text)),
  );
}
