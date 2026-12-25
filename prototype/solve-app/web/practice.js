"use strict";
// 푼 판을 직접 쳐 보는 연습. `app.js`보다 먼저 읽히므로, 여기서는 함수와 값만 정하고 화면은 건드리지 않는다.

/** 내 시작 패 가운데 전략대로 여기까지 오는 몫이 이보다 작으면 채점이 덜 정확하다고 알린다. */
const RARE_SHARE = 0.01;
const SIDES = ["oop", "ip"];

/**
 * 연습하는 판. `turn`은 서버가 준 지금 차례이고, `chosen`은 거기서 고른 행동의 번호, `coming`은 그다음 차례의
 * 약속이다. `losses`는 이번 판의 결정마다 본 손해다.
 */
const practice = { on: false };

/** 새 판을 열면 연습하던 것을 버린다. */
function resetPractice() {
  Object.assign(practice, {
    on: false, hero: 0, turn: null, chosen: null, coming: null, losses: [], score: newScore(),
  });
  $("practice").hidden = true;
  $("play").textContent = "직접 쳐 보기";
}

function enterPractice() {
  practice.on = true;
  $("result").hidden = true;
  $("practice").hidden = false;
  $("play").textContent = "전략 보기";
  if (practice.turn) renderPractice();
  else dealHand();
}

/** 연습은 그대로 두고 전략을 보여 준다. `hand`를 주면 그 패를 골라 둔다. */
function leavePractice(path, hand) {
  practice.on = false;
  $("practice").hidden = true;
  $("play").textContent = "연습으로 돌아가기";
  if (hand) {
    view.hand = className(hand);
    view.kept = { path, hand: view.hand };
  }
  go(path);
}

/** 새 패를 받는다. 자리를 정하지 않았으면 번갈아 앉는다. */
function dealHand() {
  const seat = $("seat").value;
  practice.hero = seat === "" ? 1 - practice.hero : Number(seat);
  practice.losses = [];
  return proceed(ask("practice", { hero: SIDES[practice.hero] }));
}

/** 다음 차례를 기다렸다가 보여 준다. */
async function proceed(coming) {
  practice.coming = coming;
  const slow = setTimeout(() => $("practice").classList.add("waiting"), 200);
  try {
    const turn = await coming;
    if (practice.coming !== coming) return;
    Object.assign(practice, { turn, chosen: null, coming: null });
    renderPractice();
  } catch (error) {
    if (practice.coming !== coming) return;
    practice.coming = null;
    $("prompt").textContent = `${error.message.replace(/\.$/, "")}. 이 판은 여기까지입니다.`;
    $("choices").replaceChildren(buttons(["다음 판", dealHand]));
  } finally {
    clearTimeout(slow);
    $("practice").classList.remove("waiting");
  }
}

function choose(index) {
  const { turn, hero } = practice;
  const at = follow(turn.path);
  const loss = lossOf(turn.decision.evs, index);
  const action = turn.decision.actions[index];
  practice.chosen = index;
  if (loss !== null) practice.losses.push(loss);
  addScore(practice.score, loss, { path: turn.path, hand: turn.hands[hero], action: label(at, hero, action) });
  const { board, pot, stack } = spot;
  const facing = at.bets[1 - hero] > at.bets[hero];
  remember({ kind: "flop", board: board.join(""), pot, stack, path: turn.path, facing }, turn.hands[hero], action, loss);
  // 채점을 읽는 동안 상대의 대답을 받아 둔다. 거절당하면 '계속'을 누를 때 알린다.
  const path = join(turn.path, action);
  practice.coming = ask("practice", { hero: SIDES[hero], hands: turn.hands, path });
  practice.coming.catch(() => {});
  renderPractice();
  $("choices").querySelector("button").focus();
}

function renderPractice() {
  const { turn, hero, chosen } = practice;
  const at = follow(turn.path);
  const { over } = turn;
  // 도중에 올인하고 콜했으면 나머지 카드는 끝에 한꺼번에 깔린다.
  const board = [...at.board, ...(over?.board ?? []).filter((name) => !at.board.includes(name))];
  const cards = board.map((name) => card(name));
  for (let i = cards.length; i < 5; i++) cards.push(element("span", "card none", i === 3 ? "턴" : "리버"));
  const left = at.stack - at.bets[hero];
  $("table").replaceChildren(...cards, element("p", "", `팟 ${bb(at.pot + at.bets[0] + at.bets[1])}, 내게 남은 칩 ${bb(left)}`));
  const seat = spot.players[hero] === "SB" ? "SB(나중에 하는 쪽)" : spot.players[hero] === "BB" ? "BB(먼저 하는 쪽)" : spot.players[hero];
  $("mine").replaceChildren(
    element("span", "", "내 패"), ...cardsOf(turn.hands[hero]),
    ...(over ? [element("span", "", "상대 패"), ...cardsOf(turn.hands[1 - hero])] : []),
  );
  $("story").textContent = `나는 ${seat}입니다. ${story(turn.path)}`;
  if (over) renderOver(over);
  else if (chosen === null) renderChoices(at, turn.decision);
  else renderVerdict(at, turn.decision, chosen);
  renderTally();
}

/** 지금까지 있었던 일. */
function story(path) {
  const parts = [];
  let before = "";
  for (const step of stepsOf(path)) {
    const at = follow(before);
    before = join(before, step);
    if (step.includes(":")) {
      const [street, name] = step.split(":");
      parts.push(`${street === "turn" ? "턴" : "리버"} ${name[0]}${SUITS[name[1]]}`);
    } else {
      parts.push(`${at.player === practice.hero ? "나" : "상대"} ${label(at, at.player, step)}`);
    }
  }
  return parts.length ? `지금까지: ${parts.join(" → ")}` : "방금 바닥에 카드가 깔렸습니다.";
}

function renderChoices(at, decision) {
  const { hero } = practice;
  const facing = at.bets[1 - hero] - at.bets[hero];
  $("prompt").textContent = facing > 0 ? `상대가 ${bb(facing)}를 더 걸었습니다. 무엇을 할까요?` : "내 차례입니다. 무엇을 할까요?";
  $("choices").replaceChildren(...decision.actions.map((action, index) => (
    actionRow(action, label(at, hero, action), "", meaning(at, hero, action), () => choose(index))
  )));
}

function renderVerdict(at, decision, chosen) {
  const { turn, hero } = practice;
  const { actions, frequencies, evs, equity, share } = decision;
  const loss = lossOf(evs, chosen);
  $("prompt").textContent = verdictOf(evs, chosen, at.pot + at.bets[0] + at.bets[1]);
  const names = actions.map((action) => label(at, hero, action));
  const notes = [];
  if (loss !== null && loss <= SIMILAR_BB && frequencies[chosen] < 0.05) {
    notes.push("전략이 이 패로 거의 고르지 않는 행동이지만, 손익은 가장 좋은 행동과 거의 같습니다.");
  }
  if (equity !== null) notes.push(`상대가 여기까지 올 만한 패들을 상대로 내 승률은 ${percent(equity)}입니다.`);
  if (share < RARE_SHARE) notes.push("전략대로라면 드물게만 오는 상황이라 채점이 덜 정확할 수 있습니다.");
  const { path, hands } = turn;
  $("choices").replaceChildren(
    buttons(["계속", () => proceed(practice.coming)], ["이 상황의 전략 보기", () => leavePractice(path, hands[hero])]),
    choiceTable(names, frequencies, evs ?? actions.map(() => null), "앞으로 버는 칩", chosen),
    ...notes.map((text) => element("p", "note", text)),
  );
}

function renderOver({ winner, categories, results }) {
  const { turn, hero, losses } = practice;
  const folded = stepsOf(turn.path).at(-1) === "fold";
  const how = !folded ? `나는 ${categories[hero]}, 상대는 ${categories[1 - hero]}입니다.`
    : winner === hero ? "상대가 패를 버렸습니다." : "내가 패를 버렸습니다.";
  const chips = `${results[hero] < 0 ? "−" : "+"}${bb(Math.abs(results[hero]))}`;
  $("prompt").textContent = `${winner === null ? "비겼습니다." : winner === hero ? "이겼습니다." : "졌습니다."} ${how} 번 칩은 ${chips}입니다.`;
  const lost = losses.reduce((sum, loss) => sum + loss, 0);
  $("choices").replaceChildren(
    buttons(["다음 판", dealHand]),
    element("p", "note", losses.length === 0 ? "이번 판에는 채점한 결정이 없었습니다."
      : lost <= SIMILAR_BB ? `이번 판의 결정 ${losses.length}번은 모두 좋았습니다.`
      : `이번 판의 결정 ${losses.length}번에서 본 손해는 모두 ${lost.toFixed(2)}bb입니다.`),
    element("p", "note", "번 칩은 플랍부터 셌고, 이긴 쪽은 플랍 전에 쌓인 팟도 가져갑니다. 한 판의 승패는 운이 크니, 실력은 결정마다의 손해로 보세요."),
  );
}

function renderTally() {
  const { score } = practice;
  $("tally").textContent = score.count > 0 ? scoreText(score)
    : "상대는 푼 전략대로 칩니다. 내 차례에 무엇을 할지 고르면 얼마나 좋은 선택이었는지 알려 드립니다.";
  $("regrets").hidden = score.mistakes.length === 0;
  $("mistakes").replaceChildren(...mistakeRows(score, ({ path, hand }) => leavePractice(path, hand)));
}
