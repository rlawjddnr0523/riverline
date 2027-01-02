"use strict";
// 내 칩과 패를 넣으면 올인(콜)과 폴드 가운데 무엇이 얼마나 나은지 바로 알려 주는 계산기. 스택마다 미리 풀어 둔 손익을
// 읽어 그 사이를 잇는다. 뒤쪽 자리의 답은 앞에 몇 명이 더 있었는지와 거의 상관없어서, 사람이 적은 테이블의 답도 가장 큰
// 테이블에서 앞사람이 모두 폴드한 것으로 본다.

/** 넣은 값을 브라우저에 남기는 이름. */
const INPUTS = "riverline-calculator";
/** 이보다 많으면 작게 올리는 선택이 중요해진다(bb). */
const DEEP_BB = 10;

/** `seat`는 내 자리, `shoved`는 먼저 올인한 자리들, `ranks`는 고른 숫자 두 개까지다. */
const calc = { open: false, chips: "", blind: "", rival: "", ante: 0, players: 9, seat: "btn", shoved: [], ranks: "", suited: false };
/** 앤티마다 받아 둔 손익. */
const gainTables = new Map();
let calcError = "";

// ───────── 계산 ─────────

const numberIn = (text) => Number(String(text).replace(/[^\d.]/g, ""));

/** 먼저 올인한 사람들까지의 경로. 사람이 적으면 모자란 만큼 앞에서 폴드한 것으로 본다. */
function calcPath({ players, seat, shoved }, most) {
  const before = seatsOf(players).slice(0, seatsOf(players).indexOf(seat));
  const entered = before.map((name) => (!shoved.includes(name) ? "fold" : name === shoved[0] ? "allin" : "call"));
  return [...Array(most - players).fill("fold"), ...entered].join("/");
}

/** 스택마다의 값 `values`를 이어 `stack`에서의 값을 읽는다. */
function between(stacks, values, stack) {
  const next = Math.max(1, stacks.findIndex((other) => other >= stack));
  const share = (stack - stacks[next - 1]) / (stacks[next] - stacks[next - 1]);
  return values[next - 1] + share * (values[next] - values[next - 1]);
}

/** `stack`에서 칩이 늘거나(`step` 1) 줄면서(-1) 답이 바뀌는 곳. 끝까지 그대로면 `null`이다. */
function turningPoint(stacks, values, stack, step) {
  const wins = between(stacks, values, stack) > 0;
  const order = step > 0 ? stacks.filter((other) => other > stack) : stacks.filter((other) => other < stack).reverse();
  const changed = order.find((other) => values[stacks.indexOf(other)] > 0 !== wins);
  if (changed === undefined) return null;
  const at = stacks.indexOf(changed);
  const [near, far] = [values[at - step], values[at]];
  const from = step > 0 ? Math.max(stack, stacks[at - step]) : Math.min(stack, stacks[at - step]);
  const start = from === stack ? between(stacks, values, stack) : near;
  return from + ((changed - from) * start) / (start - far);
}

/** 넣은 값으로 낸 답. 아직 답할 수 없으면 `{ wait: 까닭 }`이다. */
function solveCalc(table) {
  const [chips, blind, rival] = [calc.chips, calc.blind, calc.rival].map(numberIn);
  if (!(chips > 0 && blind > 0)) return { wait: "내 칩과 빅 블라인드를 적어 주세요." };
  const isCall = calc.shoved.length > 0;
  const mine = chips / blind;
  const limited = calc.shoved.length === 1 && rival > 0 && rival < chips;
  const wanted = limited ? rival / blind : mine;
  if (calc.seat === "bb" && !isCall) return { mine, wait: "앞에서 모두 폴드하면 BB는 그대로 이깁니다. 올인한 사람이 있으면 위에서 골라 주세요." };
  const { stacks } = table;
  if (wanted > stacks.at(-1)) {
    return { mine, wait: `${bb(stacks.at(-1))}가 넘으면 올인과 폴드만으로는 답할 수 없습니다. 작게 올리거나 콜하고 플랍을 보는 선택까지 따져야 합니다.` };
  }
  const stack = Math.max(stacks[0], wanted);
  const path = calcPath(calc, table.players);
  const row = table.paths.indexOf(path);
  const valuesOf = (hand) => table.gains.map((rows) => rows[row][hand] / 100);
  const gains = new Map(table.hands.map((name, hand) => [name, between(stacks, valuesOf(hand), stack)]));
  const entering = table.hands.filter((name) => gains.get(name) > 0);
  const share = entering.reduce((sum, name) => sum + comboCount(name), 0) / 1326;
  const answer = { mine, stack, wanted, limited, isCall, blind, gains, share, hand: null };
  if (calc.ranks.length < 2) return answer;
  const hand = calc.ranks + (calc.ranks[0] === calc.ranks[1] ? "" : calc.suited ? "s" : "o");
  const values = valuesOf(table.hands.indexOf(hand));
  const gain = gains.get(hand);
  return { ...answer, hand, gain, turn: turningPoint(stacks, values, stack, gain > 0 ? 1 : -1), most: stacks.at(-1) };
}

// ───────── 화면 ─────────

/** `[글, 값]`마다 단추 하나. 누르면 `go(값)`을 하고 다시 그린다. */
function calcButtons(id, pairs, isOn, go) {
  $(id).replaceChildren(...pairs.map(([text, value]) => {
    const button = element("button", "", text);
    button.type = "button";
    button.setAttribute("aria-pressed", isOn(value));
    button.onclick = () => {
      go(value);
      renderCalc();
      [...$(id).children].find((other) => other.textContent === text)?.focus({ preventScroll: true });
    };
    return button;
  }));
}

function pickRank(rank) {
  calc.ranks = calc.ranks.length === 2 ? rank : calc.ranks + rank;
  calc.ranks = [...calc.ranks].sort((a, b) => RANKS.indexOf(a) - RANKS.indexOf(b)).join("");
}

function renderInputs() {
  const seats = seatsOf(calc.players);
  if (!seats.includes(calc.seat)) calc.seat = seats[0];
  const before = seats.slice(0, seats.indexOf(calc.seat));
  calc.shoved = before.filter((name) => calc.shoved.includes(name)).slice(0, 2);
  const named = (names) => names.map((name) => [SEAT_NAMES[name], name]);
  calcButtons("calcAnte", [["없음", 0], ["있음", 1]], (ante) => calc.ante === ante, (ante) => { calc.ante = ante; });
  calcButtons("calcPlayers", [2, 3, 4, 5, 6, 7, 8, 9].map((count) => [`${count}명`, count]), (count) => calc.players === count, (count) => { calc.players = count; });
  calcButtons("calcSeat", named(seats), (name) => calc.seat === name, (name) => { calc.seat = name; });
  calcButtons("calcShoved", [["없음", null], ...named(before)], (name) => (name ? calc.shoved.includes(name) : calc.shoved.length === 0), (name) => {
    if (!name) calc.shoved = [];
    else if (calc.shoved.includes(name)) calc.shoved = calc.shoved.filter((other) => other !== name);
    else calc.shoved = [...calc.shoved.slice(-1), name];
  });
  $("calcShovedBox").hidden = before.length === 0;
  $("calcRivalBox").hidden = calc.shoved.length !== 1;
  calcButtons("calcRanks", [...RANKS].map((rank) => [rank === "T" ? "10" : rank, rank]), (rank) => calc.ranks.includes(rank), pickRank);
  const isPair = calc.ranks[0] === calc.ranks[1];
  $("calcSuitBox").hidden = calc.ranks.length < 2 || isPair;
  calcButtons("calcSuit", [["다른 무늬", false], ["같은 무늬", true]], (suited) => calc.suited === suited, (suited) => { calc.suited = suited; });
}

/** 답을 한 줄로 적은 것과, 그 까닭. */
function calcWords({ hand, gain, isCall, blind, turn, most, limited }) {
  const act = isCall ? "콜" : "올인";
  // 푼 스택 사이를 이은 값이라, 클 때는 소수 둘째 자리를 믿을 수 없다.
  const size = `평균 ${Math.abs(gain).toFixed(Math.abs(gain) < 1 ? 2 : 1)}bb(칩 ${Number((Math.abs(gain) * blind).toPrecision(2)).toLocaleString("ko-KR")}개쯤)`;
  const chips = isCall ? "걸린 칩" : "내 칩";
  if (Math.abs(gain) <= SIMILAR_BB) return [`${josa(act, ["과", "와"])} 폴드가 비슷합니다`, `${hand}는 어느 쪽을 골라도 손익이 거의 같습니다.`];
  if (gain > 0) {
    const until = turn === null ? `${bb(most)}까지는 계속 ${act}이 낫습니다` : `${bb(turn)}쯤을 넘으면 폴드가 낫습니다`;
    return [act, `${act}이 폴드보다 ${size} 더 법니다. ${chips}이 ${until}.`];
  }
  return ["폴드", `${act}하면 폴드보다 ${size} 손해입니다.${turn === null || limited ? "" : ` ${chips}이 ${bb(turn)}쯤보다 적으면 ${act}이 낫습니다.`}`];
}

function renderAnswer() {
  const table = gainTables.get(calc.ante);
  const answer = table ? solveCalc(table) : { wait: calcError || "계산기의 표를 받고 있습니다." };
  const { mine, wait, hand, stack, wanted, limited, isCall, gains, share } = answer;
  $("calcSize").textContent = mine ? `내 칩은 ${bb(mine)}입니다.` : "";
  $("calcDetail").hidden = Boolean(wait);
  $("calcDot").className = "dot";
  const notes = [];
  if (wait || !hand) {
    $("calcTitle").textContent = "";
    $("calcText").textContent = wait ?? "받은 카드 두 장을 골라 주세요.";
  } else {
    const [title, text] = calcWords(answer);
    $("calcDot").className = `dot ${kind(title === "폴드" ? "fold" : title === "콜" ? "call" : title === "올인" ? "allin" : "")}`;
    $("calcTitle").textContent = title;
    $("calcText").textContent = text;
  }
  $("calcDot").hidden = $("calcTitle").hidden = Boolean(wait) || !hand;
  const before = calc.shoved.length ? `${calc.shoved.map((name) => SEAT_NAMES[name]).join(", ")} 올인` : "앞에서 모두 폴드";
  $("calcGiven").textContent = wait ? "" : [hand, bb(mine), SEAT_NAMES[calc.seat], before, `${calc.players}명`, calc.ante ? "앤티 있음" : "앤티 없음"].filter(Boolean).join(" · ");
  if (!wait) {
    if (wanted < stack) notes.push(`${bb(stack)}보다 적은 칩은 따로 풀지 않아 ${bb(stack)}의 답을 보여 드립니다.`);
    if (limited) notes.push(`상대가 가진 만큼만 걸리므로 ${bb(wanted)}로 봅니다.`);
    if (!isCall && stack > DEEP_BB) notes.push("칩이 10bb를 넘으면 올인보다 2bb쯤으로 작게 올리는 편이 나은 패가 많아집니다. 폴드로 나온 패도 작게 올리면 이득일 수 있습니다. 앤티가 없을 때의 답은 15bb 표에서 볼 수 있습니다.");
    const act = isCall ? "call" : "allin";
    $("calcShare").textContent = `이 상황에서는 가능한 패의 ${percent(share)}쯤으로 ${preflopLabel(act)}합니다.`;
    $("calcMatrix").replaceChildren(handMatrix(["fold", act], ["폴드", preflopLabel(act)], hand, (name) => {
      const gain = gains.get(name);
      const enters = Math.abs(gain) <= SIMILAR_BB ? 0.5 : Number(gain > 0);
      return { height: 1, frequencies: [1 - enters, enters], onclick: () => { Object.assign(calc, { ranks: name.slice(0, 2), suited: name[2] === "s" }); renderCalc(); } };
    }));
  }
  $("calcNotes").replaceChildren(...notes.map((text) => element("p", "note", text)));
}

/** 앤티에 맞는 손익을 받아 둔다. */
async function loadGains(ante) {
  calcError = "";
  try {
    gainTables.set(ante, window.packedGains?.find((table) => table.ante === ante) ?? await ask(`all-in?ante=${ante}`));
  } catch (error) {
    calcError = error.message;
  }
  if (calc.ante === ante) renderAnswer();
}

function renderCalc() {
  renderInputs();
  renderAnswer();
  if (!gainTables.has(calc.ante)) loadGains(calc.ante);
  keepInputs();
}

function keepInputs() {
  try {
    localStorage.setItem(INPUTS, JSON.stringify(calc));
  } catch {
    // 저장을 막아 둔 브라우저에서는 열 때마다 새로 적는다.
  }
}

/** 계산기를 열거나 닫는다. */
function openCalc(open) {
  calc.open = open;
  $("body").classList.toggle("calculating", open);
  $("about").hidden = open;
  $("toCalc").setAttribute("aria-pressed", open);
  if (open) renderCalc();
  else keepInputs();
}

function beginCalc() {
  try {
    const { chips, blind, ante, players, seat, open } = JSON.parse(localStorage.getItem(INPUTS)) ?? calc;
    if (seatsOf(players).includes(seat) && [0, 1].includes(ante)) Object.assign(calc, { chips, blind, ante, players, seat, open });
  } catch {
    // 남긴 것이 없거나 읽을 수 없으면 처음 값으로 연다.
  }
  for (const [id, name] of [["calcChips", "chips"], ["calcBlind", "blind"], ["calcRival", "rival"]]) {
    $(id).value = calc[name];
    $(id).oninput = () => { calc[name] = $(id).value; renderAnswer(); keepInputs(); };
  }
}
