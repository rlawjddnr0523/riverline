"use strict";
const RANKS = "AKQJT98765432";
const SUITS = { s: "♠", h: "♥", d: "♦", c: "♣" };
/** 여기까지 다듬으면 멈춘다. 처음 팟에 대한 비율이다. */
const TARGET = 0.0015;
/** 여기까지 오면 손익은 안정되고 비율은 아직 움직인다(ADR 0003). */
const ROUGH = 0.005;
/** 두 행동의 손익 차이가 이보다 작으면 어느 쪽이든 비슷하다고 알린다. */
const SIMILAR_BB = 0.03;
/** 가장 자주 오는 패와 비교해 이보다 드물면 빈 칸으로 둔다. */
const EMPTY_SHARE = 0.01;
/** 오차가 이 배만큼 줄 때마다 보고 있는 전략을 새로 받는다. */
const REFRESH = 0.8;
const ENTRIES = {
  raiseCall: "SB가 올리고 BB가 콜",
  limpCheck: "SB가 콜만 하고 BB가 체크",
  limpRaiseCall: "SB가 콜, BB가 올리고 SB가 콜",
  threeBetCall: "SB가 올리고, BB가 다시 올리고, SB가 콜",
};

/** 풀고 있거나 푼 판. 아직 없으면 `null`이다. */
let spot = null;
/**
 * 보고 있는 곳. `node`는 `path`의 결정이거나, 카드를 고를 차례면 `{ card }`다. `wanted`는 마지막으로 가려고 한
 * 곳이고, 그 답을 기다리는 동안 `waiting`이 참이다. `kept`는 연습하다 보러 온 곳과 그때 들고 있던 패다. 그 패는
 * 드물어도 보여 준다.
 */
const view = { path: "", hand: null, kept: null, node: null, exploitability: Infinity, wanted: "", waiting: false, asked: 0 };
/** 지금 풀이가 멈출 오차. 처음에는 `TARGET`이고 더 정밀하게 풀면 낮아진다. */
let goal = TARGET;
/** 진행을 물은 기록: [걸린 시간(초), 오차]. 남은 시간을 어림한다. */
let history = [];
const picked = [];

const $ = (id) => document.getElementById(id);
const join = (path, step) => (path ? path + "/" + step : step);
const bb = (value) => `${Number(value.toFixed(1))}bb`;
const percent = (value) => (value > 0 && value < 0.01 ? "1% 미만" : Math.round(100 * value) + "%");
const signed = (value) => (value < -0.004 ? "−" : "") + Math.abs(value).toFixed(2);
const sleep = (milliseconds) => new Promise((resolve) => setTimeout(resolve, milliseconds));
const stepsOf = (path) => (path ? path.split("/") : []);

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

// ───────── 판 고르기 ─────────

const chosen = (name) => document.querySelector(`input[name="${name}"]:checked`).value;

function request() {
  const entry = chosen("entry");
  const start = entry === "custom"
    ? {
      kind: "custom", oop: $("oop").value, ip: $("ip").value,
      pot: Number($("pot").value), stack: Number($("left").value), aggressor: $("aggressor").value || null,
    }
    : { kind: "preflop", stack: Number($("stack").value), entry };
  return { board: picked.join(""), start, sizes: chosen("sizes"), target: TARGET, quiet: $("quiet").checked };
}

function renderPicker() {
  const deck = [];
  for (const suit of Object.keys(SUITS)) {
    for (const rank of RANKS) {
      const name = rank + suit;
      const made = card(name, "button");
      made.type = "button";
      made.setAttribute("aria-pressed", picked.includes(name));
      made.disabled = picked.length === 3 && !picked.includes(name);
      made.onclick = () => {
        if (picked.includes(name)) picked.splice(picked.indexOf(name), 1);
        else picked.push(name);
        renderPicker();
        $("picker").querySelector(`[aria-label="${name}"]`).focus();
        changed();
      };
      deck.push(made);
    }
  }
  $("picker").replaceChildren(...deck);
  const cards = picked.map((name) => card(name));
  while (cards.length < 3) cards.push(element("span", "card none", "?"));
  $("picked").replaceChildren(...cards);
}

function shuffle() {
  const deck = Object.keys(SUITS).flatMap((suit) => [...RANKS].map((rank) => rank + suit));
  picked.length = 0;
  while (picked.length < 3) picked.push(deck.splice(Math.floor(Math.random() * deck.length), 1)[0]);
  renderPicker();
  changed();
}

function complain(error) {
  $("problem").textContent = error ? error.message : "";
  $("problem").hidden = !error;
}

let stacks = 0;
/** 고른 스택에서 상황마다 얼마나 자주 나오는지 보여 주고, 거의 나오지 않는 상황은 고를 수 없게 한다. */
async function stackChanged() {
  const mine = ++stacks;
  const stack = $("stack").value;
  let found;
  try {
    found = await ask("situations?stack=" + stack);
  } catch (error) {
    if (mine === stacks) complain(error);
    return;
  }
  if (mine !== stacks) return;
  for (const [entry, reach] of Object.entries(found)) {
    const input = document.querySelector(`input[name="entry"][value="${entry}"]`);
    input.disabled = reach === null;
    input.closest("label").classList.toggle("off", reach === null);
    input.closest("label").querySelector("em").textContent = reach === null
      ? `${stack}bb에서는 거의 나오지 않습니다`
      : `100판에 ${reach < 0.01 ? "한 번도 안 되게" : `${Math.round(100 * reach)}번쯤`} 나옵니다`;
  }
  if (document.querySelector('input[name="entry"]:checked').disabled) {
    const common = Object.keys(found).sort((a, b) => (found[b] ?? 0) - (found[a] ?? 0))[0];
    document.querySelector(`input[name="entry"][value="${common}"]`).checked = true;
    changed();
  }
}

let changes = 0;
/** 고른 것이 바뀌면 잠깐 기다렸다가 필요한 메모리를 묻는다. */
function changed() {
  const custom = chosen("entry") === "custom";
  $("custom").hidden = !custom;
  $("stack").disabled = custom;
  const mine = ++changes;
  complain(null);
  $("solve").disabled = picked.length !== 3;
  $("estimate").textContent = picked.length === 3 ? "" : "바닥에 깔린 카드 세 장을 골라 주세요.";
  if (picked.length !== 3) return;
  setTimeout(async () => {
    if (mine !== changes) return;
    try {
      const { memoryBytes, limitBytes, pot, stack } = await ask("estimate", request());
      if (mine !== changes) return;
      const gigabytes = (bytes) => (bytes < 0.1 * 2 ** 30 ? "0.1GB보다 적게" : `${(bytes / 2 ** 30).toFixed(1)}GB`);
      const fits = memoryBytes <= limitBytes;
      $("solve").disabled = !fits;
      $("estimate").textContent = `팟 ${bb(pot)}, 남은 칩 ${bb(stack)}. `
        + (fits ? `메모리를 ${gigabytes(memoryBytes)} 씁니다.` : `메모리가 ${gigabytes(memoryBytes)} 필요해 한도 ${gigabytes(limitBytes)}를 넘습니다. '간단히'를 골라 보세요.`);
    } catch (error) {
      if (mine !== changes) return;
      $("solve").disabled = true;
      complain(error);
    }
  }, 250);
}

const titleOf = (from) => (from.kind === "preflop" ? `${from.stack}bb, ${ENTRIES[from.entry]}` : "직접 적은 레인지");

/** 저장해 둔 판을 보여 준다. */
function renderLibrary(entries) {
  $("library").hidden = entries.length === 0;
  $("saved").replaceChildren(...entries.map(({ id, request: { board, start: from, sizes }, exploitability, savedAt, bytes }) => {
    const row = element("li");
    const what = element("span", "what", titleOf(from));
    const when = new Date(1000 * savedAt).toLocaleString("ko-KR", { month: "long", day: "numeric", hour: "numeric", minute: "2-digit" });
    what.append(element("small", "", `${sizes === "two" ? "자세히" : "간단히"}, 오차 ${(100 * exploitability).toFixed(2)}%, ${when}, ${(bytes / 1e6).toFixed(1)}MB`));
    const show = element("button", "", "열기");
    show.type = "button";
    show.onclick = () => ask("open", { id }).then(open, complain);
    const remove = element("button", "", "지우기");
    remove.type = "button";
    remove.onclick = () => {
      // 한 번 더 눌러야 지운다.
      if (remove.textContent === "지우기") {
        remove.textContent = "정말 지울까요?";
        setTimeout(() => { remove.textContent = "지우기"; }, 4000);
      } else {
        ask("delete", { id }).then(renderLibrary, complain);
      }
    };
    row.append(...board.match(/../g).map((name) => card(name)), what, show, remove);
    return row;
  }));
}

const loadLibrary = () => ask("library").then(renderLibrary, complain);

async function start(event) {
  event.preventDefault();
  $("solve").disabled = true;
  try {
    open(await ask("solve", request()));
  } catch (error) {
    complain(error);
  }
  $("solve").disabled = false;
}

/** 서버가 맡은 판을 화면에 연다. */
function open(status) {
  const { request: asked, pot, stack } = status;
  const { start: from } = asked;
  const preflop = from.kind === "preflop";
  spot = {
    board: asked.board.match(/../g), pot, stack,
    players: preflop ? ["BB", "SB"] : ["먼저 하는 쪽", "나중에 하는 쪽"],
    title: titleOf(from),
    guessed: preflop,
  };
  Object.assign(view, { path: "", hand: null, kept: null, node: null, exploitability: Infinity, wanted: "", waiting: false });
  history = [];
  $("setup").hidden = true;
  $("library").hidden = true;
  $("progress").hidden = false;
  $("result").hidden = true;
  $("main").replaceChildren();
  $("side").hidden = true;
  resetPractice();
  showProgress(status);
  watch();
}

// ───────── 진행 ─────────

let watching = 0;
/** 풀이가 멈출 때까지 진행을 묻는다. */
async function watch() {
  const mine = ++watching;
  while (mine === watching) {
    let status;
    try {
      status = await ask("status");
    } catch (error) {
      $("state").textContent = error.message;
      await sleep(2000);
      continue;
    }
    if (mine !== watching || !status) return;
    showProgress(status);
    const { exploitability, state } = status.progress;
    if (state !== "solving") {
      // 가던 곳에 도착한 뒤에, 마지막 답이 아니면 새로 받는다.
      while (view.waiting) await sleep(50);
      if (mine === watching && exploitability !== null && view.exploitability > exploitability) await go(view.wanted);
      return;
    }
    // 첫 오차를 잰 뒤부터 보여 주고, 오차가 꽤 줄 때마다 새로 받는다. 다른 곳으로 가는 중이면 그 답이 새것이다.
    if (exploitability !== null && !view.waiting && exploitability <= view.exploitability * REFRESH) go(view.wanted);
    await sleep(500);
  }
}

function showProgress({ progress, saveError }) {
  const { state, iterations, exploitability, first_exploitability: first, target, seconds } = progress;
  goal = target;
  const done = state === "finished";
  const known = exploitability !== null;
  if (state === "solving" && known && history.at(-1)?.[1] !== exploitability) history.push([seconds, exploitability]);
  const share = done ? 1 : known && first > target ? Math.log(first / exploitability) / Math.log(first / target) : 0;
  const width = Math.round(100 * Math.min(Math.max(share, 0), 1));
  $("track").hidden = state === "saved";
  $("fill").style.width = `${width}%`;
  $("track").setAttribute("aria-valuenow", width);
  const error = known ? `오차 ${(100 * exploitability).toFixed(2)}%` : "첫 계산을 하고 있습니다";
  const time = duration(seconds);
  const left = state === "solving" ? remaining(target, first) : null;
  const text = {
    solving: `${error}${known ? `, 목표 ${(100 * target).toFixed(2)}%` : ""}. ${time} 지났습니다.`
      + (left === null ? "" : ` 앞으로 ${duration(left)}쯤 걸립니다.`)
      + (!known ? "" : exploitability <= target ? " 저장하고 있습니다." : exploitability > ROUGH ? " 아직 거칠어서 전략이 많이 바뀔 수 있습니다." : " 손익은 이제 믿을 만하고, 비율은 조금 더 바뀔 수 있습니다."),
    stopped: `멈췄습니다. ${error}, ${time} 걸렸습니다.`,
    finished: `다 풀었습니다. ${error}, ${time} 걸렸습니다. ` + (saveError ? `저장하지 못했습니다: ${saveError}` : "저장해 두었으니 나중에 다시 볼 수 있습니다."),
    saved: `저장해 둔 답입니다. ${error}. 리버는 볼 때마다 다시 풀어서 조금 걸립니다.`,
    failed: "풀지 못하고 끝났습니다. 다른 판을 골라 주세요.",
  }[state];
  $("state").textContent = text;
  $("state").title = `${iterations}번 되풀이했습니다. 오차는 상대가 이 전략의 약점을 끝까지 파고들 때 한 판에 잃는 칩이 처음 팟의 몇 %인지입니다.`;
  $("stop").hidden = state !== "solving";
  $("resume").hidden = state !== "stopped";
  $("finer").hidden = !done;
  $("play").hidden = !known || exploitability > ROUGH;
  $("again").hidden = state === "solving";
}

function duration(seconds) {
  const whole = Math.max(1, Math.round(seconds));
  return whole < 60 ? `${whole}초` : whole < 3600 ? `${Math.floor(whole / 60)}분${whole % 60 ? ` ${whole % 60}초` : ""}` : `${(whole / 3600).toFixed(1)}시간`;
}

/**
 * 앞으로 걸릴 시간(초). 오차는 시간의 거듭제곱에 반비례해 주는데, 처음에는 그 지수가 들쭉날쭉하다. 그래서 오차가
 * 처음의 1/4 아래로 준 뒤에만 어림하고, 지수는 흔히 나오는 1~2 사이로 자른다.
 */
function remaining(target, first) {
  if (history.length < 4) return null;
  const [seconds, error] = history.at(-1);
  if (error > first / 4) return null;
  const [earlier, before] = history[Math.floor(history.length / 2) - 1];
  const slope = Math.log(before / error) / Math.log(seconds / earlier);
  return seconds * ((error / target) ** (1 / Math.min(Math.max(slope, 1), 2)) - 1);
}

async function resume(target) {
  try {
    history = [];
    showProgress(await ask("resume", { target }));
    watch();
  } catch (error) {
    $("state").textContent = error.message;
  }
}

// ───────── 전략 보기 ─────────

/** 경로를 따라가며 보드, 팟, 남은 칩, 다음에 행동할 사람을 구한다. 거리마다 먼저 하는 쪽부터 번갈아 한다. */
function follow(path) {
  const at = { board: [...spot.board], pot: spot.pot, stack: spot.stack, bets: [0, 0], player: 0 };
  for (const step of stepsOf(path)) {
    if (step.includes(":")) {
      at.pot += 2 * at.bets[0];
      at.stack -= at.bets[0];
      at.bets = [0, 0];
      at.player = 0;
      at.board.push(step.split(":")[1]);
    } else {
      at.bets[at.player] = betAfter(at, at.player, step);
      at.player = 1 - at.player;
    }
  }
  return at;
}

/** `player`가 `action`을 한 뒤에 이번 거리에서 낸 칩의 합. */
function betAfter(at, player, action) {
  const theirs = at.bets[1 - player];
  if (action === "call") return theirs;
  if (action === "allin") return at.stack;
  if (action.startsWith("bet")) return (at.pot * Number(action.slice(3))) / 100;
  if (action.startsWith("raise")) return theirs * Number(action.slice(5));
  return at.bets[player];
}

function kind(action) {
  if (action === "fold") return "fold";
  if (action === "allin") return "allin";
  if (action.startsWith("raise")) return "raise";
  if (action.startsWith("bet")) return Number(action.slice(3)) > 60 ? "big" : "raise";
  return "passive";
}

function label(at, player, action) {
  const names = { fold: "폴드", check: "체크", call: "콜", allin: `올인 ${bb(at.stack)}` };
  if (names[action]) return names[action];
  const size = bb(betAfter(at, player, action));
  return action.startsWith("bet") ? `벳 ${size}` : `${size}로 레이즈`;
}

function meaning(at, player, action) {
  if (action === "fold") return "패를 버립니다";
  if (action === "check") return "칩을 더 걸지 않고 넘깁니다";
  if (action === "call") return `${bb(at.bets[1 - player] - at.bets[player])}를 더 내고 맞춥니다`;
  if (action === "allin") return "남은 칩을 전부 겁니다";
  if (action.startsWith("bet")) return `팟의 ${action.slice(3)}%를 겁니다`;
  return "상대가 건 것보다 더 겁니다";
}

/** 행동 뒤에 무엇이 오는지. */
function after(path, action, next) {
  if (next === "decision") return "누르면 상대의 대답을 봅니다";
  if (next === "card") return "누르면 다음 카드를 고릅니다";
  if (action === "fold") return "여기서 판이 끝납니다";
  return follow(path).board.length === 5 ? "패를 공개하고 승부합니다" : "카드를 끝까지 깔고 승부합니다";
}

function card(name, tag = "span") {
  const made = element(tag, `card ${name[1]}`, `${name[0]}${SUITS[name[1]]}`);
  made.setAttribute("aria-label", name);
  return made;
}

const className = (combo) => {
  const [a, b] = [combo[0], combo[2]];
  const [high, low] = RANKS.indexOf(a) <= RANKS.indexOf(b) ? [a, b] : [b, a];
  return high + low + (high === low ? "" : combo[1] === combo[3] ? "s" : "o");
};

/** 노드의 콤보를 시작 패 종류마다 모은다. */
function classes(node) {
  const found = {};
  for (const [combo, [reach, frequencies, evs, equity]] of Object.entries(node.combos)) {
    const group = (found[className(combo)] ??= { reach: 0, combos: [], frequencies: node.actions.map(() => 0) });
    group.reach += reach;
    group.combos.push({ combo, reach, frequencies, evs, equity });
    frequencies.forEach((frequency, index) => { group.frequencies[index] += reach * frequency; });
  }
  for (const group of Object.values(found)) {
    if (group.reach > 0) group.frequencies = group.frequencies.map((sum) => sum / group.reach);
    group.share = group.reach / group.combos.length;
    group.combos.sort((a, b) => b.reach - a.reach);
  }
  return found;
}

/** `path`의 전략을 받아 보여 준다. 할 수 있는 행동이 하나뿐이면 그다음으로 간다. */
async function go(path) {
  const mine = ++view.asked;
  view.wanted = path;
  view.waiting = true;
  const slow = setTimeout(() => $("result").classList.add("waiting"), 200);
  try {
    let node;
    for (;;) {
      node = await ask("node?path=" + encodeURIComponent(path));
      if (mine !== view.asked) return;
      if (node.card || node.actions.length > 1 || node.next[0] === "over") break;
      path = join(path, node.actions[0]);
    }
    view.path = path;
    view.node = node;
    if (node.exploitability !== undefined) view.exploitability = node.exploitability;
    render();
  } catch (error) {
    if (mine === view.asked) $("question").textContent = error.message;
  } finally {
    clearTimeout(slow);
    if (mine === view.asked) {
      view.waiting = false;
      $("result").classList.remove("waiting");
    }
  }
}

function render() {
  const { path, node } = view;
  const at = follow(path);
  $("result").hidden = practice.on;
  $("about").textContent = `${spot.title}. 처음 팟 ${bb(spot.pot)}, 처음에 남은 칩 ${bb(spot.stack)}.`
    + (spot.guessed ? " 두 사람의 시작 패는 승률로 어림한 플랍 전 전략에서 왔습니다." : "");
  renderBoard(at);
  renderPath();
  $("side").hidden = Boolean(node.card);
  if (node.card) return renderDeck(at, node.card);
  const { player } = node;
  const groups = classes(node);
  if (Object.keys(groups).length === 0) {
    $("side").hidden = true;
    $("question").textContent = `전략대로라면 여기까지 오지 않습니다. ${spot.players[player]}에게는 이 길로 오는 패가 없습니다.`;
    return $("main").replaceChildren();
  }
  const most = Math.max(...Object.values(groups).map((group) => group.share));
  const visible = (name) => groups[name] && most > 0 && (groups[name].share / most >= EMPTY_SHARE || name === view.kept?.hand);
  if (!visible(view.hand)) {
    view.hand = Object.keys(groups).filter(visible).sort((a, b) => groups[b].reach - groups[a].reach)[0];
  }
  const facing = at.bets[1 - player] - at.bets[player];
  $("question").textContent = `${spot.players[player]}의 차례입니다. `
    + (facing > 0 ? `상대가 ${bb(facing)}를 더 걸었습니다. 어떤 패로 무엇을 할까요?` : "먼저 걸지, 체크할지 고릅니다.")
    + (view.kept?.path === path && !groups[view.kept.hand] ? ` 전략대로라면 연습에서 든 ${view.kept.hand}로는 여기까지 오지 않습니다.` : "");
  renderMatrix(at, node, groups, most, visible);
  renderActions(at, node);
  renderHand(at, node, groups[view.hand]);
}

function renderBoard(at) {
  const cards = at.board.map((name) => card(name));
  for (let i = cards.length; i < 5; i++) cards.push(element("span", "card none", i === 3 ? "턴" : "리버"));
  $("board").replaceChildren(...cards, element("p", "", `팟 ${bb(at.pot + at.bets[0] + at.bets[1])}`));
}

function renderPath() {
  const parts = [];
  const add = (text, path) => {
    const button = element("button", "", text);
    button.type = "button";
    button.disabled = path === view.path;
    button.onclick = () => go(path);
    if (parts.length) parts.push(element("span", "", "→"));
    parts.push(button);
  };
  add("플랍", "");
  let path = "";
  for (const step of stepsOf(view.path)) {
    const at = follow(path);
    path = join(path, step);
    if (step.includes(":")) {
      const [street, name] = step.split(":");
      add(`${street === "turn" ? "턴" : "리버"} ${name[0]}${SUITS[name[1]]}`, path);
    } else {
      add(`${spot.players[at.player]} ${label(at, at.player, step)}`, path);
    }
  }
  $("path").replaceChildren(...parts);
}

function renderDeck(at, street) {
  $("question").textContent = `${street === "turn" ? "턴" : "리버"} 카드를 고르세요.`;
  const deck = element("div", "deck");
  for (const suit of Object.keys(SUITS)) {
    for (const rank of RANKS) {
      const name = rank + suit;
      const open = !at.board.includes(name);
      const made = card(name, open ? "button" : "span");
      if (open) {
        made.type = "button";
        made.onclick = () => go(join(view.path, `${street}:${name}`));
      } else {
        made.classList.add("off");
      }
      deck.append(made);
    }
  }
  $("main").replaceChildren(deck);
}

function renderMatrix(at, node, groups, most, visible) {
  const matrix = element("div", "matrix");
  for (let row = 0; row < 13; row++) {
    for (let column = 0; column < 13; column++) {
      const [high, low] = [RANKS[Math.min(row, column)], RANKS[Math.max(row, column)]];
      const name = high + low + (row === column ? "" : column > row ? "s" : "o");
      const shown = visible(name);
      const cell = element(shown ? "button" : "div", shown ? "cell" : "cell empty");
      if (shown) {
        const group = groups[name];
        cell.type = "button";
        cell.setAttribute("aria-pressed", name === view.hand);
        const summary = node.actions.map((action, index) => [label(at, node.player, action), group.frequencies[index]])
          .filter(([, frequency]) => frequency >= 0.005)
          .map(([text, frequency]) => `${text} ${percent(frequency)}`);
        cell.title = `${name}: ${summary.join(", ")}`;
        cell.setAttribute("aria-label", cell.title);
        const bars = element("div", "bars");
        bars.style.height = `${(100 * group.share) / most}%`;
        node.actions.forEach((action, index) => {
          const bar = element("div", kind(action));
          bar.style.width = `${100 * group.frequencies[index]}%`;
          bars.append(bar);
        });
        cell.append(bars);
        cell.onclick = () => { view.hand = name; render(); };
      }
      cell.append(element("span", "name", name));
      matrix.append(cell);
    }
  }
  $("main").replaceChildren(matrix, element("p", "legend",
    "칸 하나가 시작 패 한 종류입니다. 색의 너비가 그 행동을 하는 비율이고, 칸이 낮게 차 있으면 여기까지 오는 일이 드문 패입니다. 빈 칸은 이 사람이 들고 있지 않은 패입니다."));
}

function renderActions(at, node) {
  $("actions").replaceChildren(...node.actions.map((action, index) => {
    const next = node.next[index];
    const row = element(next === "over" ? "div" : "button", "action");
    if (next !== "over") {
      row.type = "button";
      row.onclick = () => go(join(view.path, action));
    }
    row.append(
      element("span", `dot ${kind(action)}`),
      element("span", "label", label(at, node.player, action)),
      element("b", "", percent(node.frequencies[index])),
      element("span", "next", `${meaning(at, node.player, action)}. ${after(view.path, action, next)}`),
    );
    return row;
  }));
}

function renderHand(at, node, group) {
  $("handTitle").textContent = `${view.hand}를 들었다면`;
  const table = element("table");
  const head = element("tr");
  head.append(element("th", "", "무늬"));
  for (const action of node.actions) head.append(element("th", "", label(at, node.player, action)));
  head.append(element("th", "", "승률"));
  const thead = element("thead");
  thead.append(head);
  const body = element("tbody");
  let close = 0;
  let known = 0;
  for (const { combo, frequencies, evs, equity } of group.combos) {
    const row = element("tr");
    const name = element("th");
    for (const part of [combo.slice(0, 2), combo.slice(2)]) name.append(element("span", part[1], part[0] + SUITS[part[1]]));
    row.append(name);
    const best = Math.max(...evs.map((ev) => ev ?? -Infinity));
    if (Number.isFinite(best)) {
      known += 1;
      if (evs.filter((ev) => best - ev <= SIMILAR_BB).length > 1) close += 1;
    }
    node.actions.forEach((action, index) => {
      const cell = element("td", evs[index] !== null && evs[index] === best ? "best" : "", percent(frequencies[index]));
      cell.append(element("small", "", evs[index] === null ? "모름" : signed(evs[index])));
      row.append(cell);
    });
    row.append(element("td", "", equity === null ? "모름" : percent(equity)));
    body.append(row);
  }
  table.append(thead, body);
  const scroll = element("div", "scroll");
  scroll.append(table);
  const notes = ["비율 아래의 작은 숫자는 그 행동을 했을 때 앞으로 버는 칩(bb)의 평균입니다. 지금 폴드하면 0입니다. 가장 큰 것을 굵게 적었습니다."];
  if (close > 0) {
    notes.push(close === known
      ? `손익 차이가 ${SIMILAR_BB}bb 이하인 행동이 있어, 그중 어느 쪽을 골라도 비슷합니다.`
      : `무늬 ${known}가지 중 ${close}가지는 손익이 거의 같은 행동이 둘 이상이라 어느 쪽을 골라도 비슷합니다.`);
  }
  $("hand").replaceChildren(scroll, ...notes.map((text) => element("p", "note", text)));
}

// ───────── 시작 ─────────

$("setup").addEventListener("submit", start);
$("setup").addEventListener("input", changed);
$("stack").addEventListener("change", stackChanged);
$("shuffle").onclick = shuffle;
$("stop").onclick = () => ask("stop", {}).catch((error) => { $("state").textContent = error.message; });
$("resume").onclick = () => resume(goal);
$("finer").onclick = () => resume(view.exploitability / 3);
$("play").onclick = () => (practice.on ? leavePractice(view.path) : enterPractice());
$("again").onclick = () => {
  watching += 1;
  $("setup").hidden = false;
  $("progress").hidden = true;
  $("result").hidden = true;
  resetPractice();
  changed();
  loadLibrary();
};
$("quiet").checked = localStorage.getItem("quiet") === "yes";
$("quiet").onchange = () => localStorage.setItem("quiet", $("quiet").checked ? "yes" : "no");
renderPicker();
changed();
stackChanged();
// 화면을 새로 열어도 풀던 판을 이어서 본다.
ask("status").then((status) => (status ? open(status) : loadLibrary()), complain);
