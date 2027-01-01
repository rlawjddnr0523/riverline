//! 화면이 보낸 JSON을 작업대의 일로 바꾸고, 답을 JSON으로 돌려준다.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use gto_solver::{
    Action, BetTree, CardSet, Combo, FlopEntry, HandCategory, HandClass, NodeDetails, PathError,
    Player, Range, SavedSolution, Solution, SpotConfig, check_node_path, estimate, parse_cards,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::charts::Charts;
use crate::library::{Library, Title};
use crate::practice::{self, Dice, Ending, Stop};
use crate::preflop::{Origin, Table, Tables};
use crate::records::{Record, Records};
use crate::workbench::{Finished, Workbench};

/// 화면에서 고를 수 있는 시작 스택(bb).
const STACKS: [f64; 4] = [10.0, 15.0, 25.0, 40.0];
/// 이보다 드물게 나오는 상황은 레인지를 믿을 수 없어 풀지 않는다.
const RAREST_START: f64 = 0.001;

/// 풀어 달라는 스팟.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpotRequest {
    /// `Ks7d2c`처럼 이어 쓴 카드 세 장. 턴이나 리버까지 정해 두면 네 장이나 다섯 장이다.
    pub board: String,
    pub start: Start,
    #[serde(default)]
    pub sizes: Sizes,
    /// 멈출 exploitability. 시작 팟에 대한 비율이다.
    pub target: f64,
    /// 코어를 일부만 써서 조용히 푼다.
    #[serde(default)]
    pub quiet: bool,
}

/// 플랍을 시작할 때의 레인지와 칩.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum Start {
    /// 프리플랍 상황. 레인지는 그 스택의 플랍 전 표에서 온다.
    Preflop { stack: f64, entry: Entry },
    /// 직접 적은 레인지.
    Custom {
        oop: String,
        ip: String,
        pot: f64,
        stack: f64,
        aggressor: Option<Side>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Entry {
    LimpCheck,
    LimpRaiseCall,
    RaiseCall,
    ThreeBetCall,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Side {
    Oop,
    Ip,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Sizes {
    /// 플랍과 턴의 벳 크기가 한 가지다. 빨리 푼다.
    #[default]
    One,
    /// 플랍과 턴의 벳 크기가 두 가지다.
    Two,
}

/// 요청에 대한 답. 본문은 언제나 JSON이다.
#[derive(Clone, PartialEq, Debug)]
pub struct Reply {
    pub status: u16,
    pub body: Value,
}

/// 요청이 잘못됐거나 지금은 할 수 없는 까닭. 화면에 그대로 보여 준다.
struct Refusal(String);

impl<E: std::fmt::Display> From<E> for Refusal {
    fn from(error: E) -> Refusal {
        Refusal(error.to_string())
    }
}

pub struct Api {
    bench: Workbench,
    memory_limit: u64,
    library: Arc<Library>,
    /// 마지막으로 연 판. 화면을 새로 열어도 이어서 볼 수 있게 한다.
    shown: Mutex<Option<Shown>>,
    tables: Tables,
    charts: Charts,
    records: Records,
}

enum Shown {
    /// 작업대가 맡은 판.
    Solved {
        request: SpotRequest,
        kept: Arc<Mutex<Kept>>,
    },
    /// 저장해 둔 판.
    Saved {
        title: Title,
        solution: Box<SavedSolution>,
    },
}

/// 목표까지 다 푼 판을 저장한 결과.
#[derive(Default)]
struct Kept {
    /// 저장한 것과 같은 답. 작업대의 답은 볼 때마다 전체를 훑지만 이것은 볼 곳만 계산해 훨씬 빠르다.
    solution: Option<SavedSolution>,
    /// 파일로 저장하지 못했으면 그 까닭.
    error: Option<String>,
}

/// 물음에 적힌 앤티(bb). 적지 않았으면 없는 것이다.
fn ante_in(query: &str) -> Result<f64, Refusal> {
    match parameter(query, "ante").unwrap_or_default().as_str() {
        "" => Ok(0.0),
        ante => Ok(ante.parse()?),
    }
}

impl Api {
    /// 예상 메모리가 `memory_limit`바이트를 넘는 스팟은 풀지 않는다. 다 푼 판은 `library`에 저장하고, 연습에서 내린
    /// 결정은 `records`에 적는다.
    pub fn new(
        memory_limit: u64,
        library: Library,
        tables: Tables,
        charts: Charts,
        records: Records,
    ) -> Api {
        Api {
            bench: Workbench::default(),
            memory_limit,
            library: Arc::new(library),
            shown: Mutex::default(),
            tables,
            charts,
            records,
        }
    }

    /// `path`는 `/api/` 다음이고, `query`는 `?` 다음이다.
    pub fn handle(&self, method: &str, path: &str, query: &str, body: &[u8]) -> Reply {
        let answer = match (method, path) {
            ("POST", "estimate") => self.estimate(body),
            ("POST", "solve") => self.solve(body),
            ("GET", "status") => Ok(self.status()),
            ("POST", "stop") => self.bench.stop().map(|()| json!({})).map_err(Refusal::from),
            ("POST", "resume") => self.resume(body),
            ("GET", "node") => self.node(query),
            ("POST", "practice") => self.practice(body),
            ("GET", "stacks") => Ok(self.stacks()),
            ("GET", "preflop") => self.preflop(query),
            ("GET", "charts") => Ok(self.charts.list()),
            ("GET", "chart") => self.chart(query),
            ("GET", "all-in") => self.gains(query),
            ("GET", "library") => Ok(json!(self.library.list())),
            ("POST", "open") => self.open(body),
            ("POST", "delete") => self.delete(body),
            ("GET", "records") => self
                .records
                .all()
                .map(|all| json!(all))
                .map_err(Refusal::from),
            ("POST", "record") => self.record(body),
            ("POST", "forget") => self
                .records
                .clear()
                .map(|()| json!([]))
                .map_err(Refusal::from),
            _ => {
                return Reply {
                    status: 404,
                    body: json!({ "error": "없는 주소입니다" }),
                };
            }
        };
        match answer {
            Ok(body) => Reply { status: 200, body },
            Err(Refusal(error)) => Reply {
                status: 400,
                body: json!({ "error": error }),
            },
        }
    }

    fn estimate(&self, body: &[u8]) -> Result<Value, Refusal> {
        let spot = self.spot(&serde_json::from_slice(body)?)?;
        let memory = estimate(&spot)?.memory_bytes;
        Ok(json!({
            "memoryBytes": memory,
            "limitBytes": self.memory_limit,
            "pot": spot.starting_pot,
            "stack": spot.effective_stack,
        }))
    }

    fn solve(&self, body: &[u8]) -> Result<Value, Refusal> {
        let request: SpotRequest = serde_json::from_slice(body)?;
        let spot = self.spot(&request)?;
        let kept = Arc::default();
        let finished = self.saver(&request, &spot, &kept);
        self.bench.start(spot, self.memory_limit, finished)?;
        *lock(&self.shown) = Some(Shown::Solved { request, kept });
        Ok(self.status())
    }

    /// 다 푼 판을 저장하는 일. 더 정밀하게 풀어 다시 끝나면 같은 파일을 고쳐 쓴다.
    fn saver(&self, request: &SpotRequest, spot: &SpotConfig, kept: &Arc<Mutex<Kept>>) -> Finished {
        let id = Library::new_id(&request.board);
        let library = Arc::clone(&self.library);
        let kept = Arc::clone(kept);
        let request = request.clone();
        let (pot, stack) = (spot.starting_pot, spot.effective_stack);
        let guessed = self.is_guessed(&request.start);
        Box::new(move |solution: &Solution| {
            let now = SystemTime::now().duration_since(UNIX_EPOCH);
            let title = Title {
                request: request.clone(),
                pot,
                stack,
                guessed,
                iterations: solution.iterations(),
                exploitability: solution.exploitability(),
                saved_at: now.unwrap_or_default().as_secs(),
            };
            let solution = SavedSolution::new(solution);
            let saved = library.save(&id, &title, &solution);
            *lock(&kept) = Kept {
                solution: Some(solution),
                error: saved.err().map(|error| error.to_string()),
            };
        })
    }

    /// 저장해 둔 판을 연다. 푸는 중이면 거절한다.
    fn open(&self, body: &[u8]) -> Result<Value, Refusal> {
        let Named { id } = serde_json::from_slice(body)?;
        let (title, solution) = self.library.open(&id)?;
        self.bench.clear()?;
        *lock(&self.shown) = Some(Shown::Saved {
            title,
            solution: Box::new(solution),
        });
        Ok(self.status())
    }

    fn delete(&self, body: &[u8]) -> Result<Value, Refusal> {
        let Named { id } = serde_json::from_slice(body)?;
        self.library.delete(&id)?;
        Ok(json!(self.library.list()))
    }

    fn resume(&self, body: &[u8]) -> Result<Value, Refusal> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Resume {
            target: f64,
        }
        let Resume { target } = serde_json::from_slice(body)?;
        self.bench.resume(target)?;
        Ok(self.status())
    }

    /// 연 판과 그 진행. 없으면 `null`이다.
    fn status(&self) -> Value {
        match &*lock(&self.shown) {
            None => Value::Null,
            Some(Shown::Saved { title, .. }) => json!({
                "request": title.request,
                "pot": title.pot,
                "stack": title.stack,
                "guessed": title.guessed,
                "progress": {
                    "state": "saved",
                    "iterations": title.iterations,
                    "exploitability": title.exploitability,
                    "first_exploitability": null,
                    "target": title.request.target,
                    "seconds": 0.0,
                },
            }),
            Some(Shown::Solved { request, kept }) => {
                let (Some(status), Ok(spot)) = (self.bench.status(), self.bench.spot()) else {
                    return Value::Null;
                };
                json!({
                    "request": request,
                    "pot": spot.starting_pot,
                    "stack": spot.effective_stack,
                    "guessed": self.is_guessed(&request.start),
                    "progress": status,
                    "saveError": lock(kept).error,
                })
            }
        }
    }

    fn node(&self, query: &str) -> Result<Value, Refusal> {
        let path = parameter(query, "path").ok_or("경로를 읽을 수 없습니다")?;
        let spot = self.shown_spot()?;
        if let Err(PathError::AwaitingCard { street, .. }) = check_node_path(&spot, &path)? {
            return Ok(json!({ "card": street }));
        }
        let (details, exploitability) = self.details(&path)?;
        let next = next_steps(&spot, &path, &details)?;
        Ok(node_json(&details, exploitability, &next))
    }

    /// 연 판의 설정.
    fn shown_spot(&self) -> Result<SpotConfig, Refusal> {
        match &*lock(&self.shown) {
            Some(Shown::Saved { solution, .. }) => Ok(solution.config().clone()),
            _ => Ok(self.bench.spot()?),
        }
    }

    /// 연 판에서 `path`의 전략과 그 답의 exploitability.
    fn details(&self, path: &str) -> Result<(NodeDetails, f64), Refusal> {
        let from = |solution: &mut SavedSolution| -> Result<_, Refusal> {
            Ok((solution.node_at(path)?, solution.exploitability()))
        };
        match &mut *lock(&self.shown) {
            Some(Shown::Saved { solution, .. }) => return from(solution),
            // 더 정밀하게 푸는 중이거나 그러다 멈췄으면 작업대의 답이 더 새것이다.
            Some(Shown::Solved { kept, .. }) if self.bench.is_finished() => {
                if let Some(solution) = &mut lock(kept).solution {
                    return from(solution);
                }
            }
            _ => {}
        }
        Ok(self.bench.node(path)?)
    }

    /// 연습할 패를 나눠 주거나(`hands`가 없을 때), 내가 고른 행동 다음을 이어 간다. 내가 고를 차례나 판의
    /// 끝까지 간다. 판의 상태는 화면이 들고 있다가 그대로 돌려준다.
    fn practice(&self, body: &[u8]) -> Result<Value, Refusal> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Practice {
            hero: Side,
            hands: Option<[String; 2]>,
            #[serde(default)]
            path: String,
        }
        let Practice {
            hero,
            hands,
            mut path,
        } = serde_json::from_slice(body)?;
        let spot = self.shown_spot()?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let mut dice = Dice::new(now.unwrap_or_default().as_nanos() as u64);
        let hands = match hands {
            Some(hands) => read_hands(&spot, &hands, &path)?,
            None => practice::deal(&spot, &mut dice)
                .ok_or("이 레인지로는 두 사람의 패를 나눌 수 없습니다")?,
        };
        let stop = practice::advance(&spot, hands, hero.into(), &mut path, &mut dice, |path| {
            Ok::<_, Refusal>(self.details(path)?.0)
        })?;
        let hands_json = hands.map(|hand| hand.to_string());
        Ok(match stop {
            Stop::Decision(details) => json!({
                "hands": hands_json,
                "path": path,
                "decision": decision_json(&details, hands[side_index(hero)]),
            }),
            Stop::Over(ending) => json!({
                "hands": hands_json,
                "path": path,
                "over": ending_json(&ending),
            }),
        })
    }

    /// 연습에서 내린 결정 하나를 적는다.
    fn record(&self, body: &[u8]) -> Result<Value, Refusal> {
        let record: Record = serde_json::from_slice(body)?;
        let hand = parse_cards(&record.hand)?;
        let is_hand = matches!(hand[..], [a, b] if a != b);
        if !is_hand || record.loss < 0.0 {
            return Err(Refusal("연습한 결정을 읽을 수 없습니다".into()));
        }
        self.records.add(&record)?;
        Ok(json!({}))
    }

    /// 고를 수 있는 스택과, 그 표가 어림한 것인지.
    fn stacks(&self) -> Value {
        let stack = |stack| json!({ "stack": stack, "guessed": !self.tables.is_solved(stack) });
        STACKS.map(stack).into()
    }

    /// `stack`의 플랍 전 표.
    fn preflop(&self, query: &str) -> Result<Value, Refusal> {
        let stack: f64 = parameter(query, "stack").unwrap_or_default().parse()?;
        Ok(table_json(&*self.tables.at(stack)?))
    }

    /// 여러 명이 앉은 테이블의 표.
    fn chart(&self, query: &str) -> Result<Value, Refusal> {
        let number = |name| parameter(query, name).unwrap_or_default();
        let (players, stack) = (number("players").parse()?, number("stack").parse()?);
        let chart = self.charts.at(players, stack, ante_in(query)?);
        chart.cloned().ok_or(Refusal("그런 표가 없습니다".into()))
    }

    /// 스택마다의 올인 손익.
    fn gains(&self, query: &str) -> Result<Value, Refusal> {
        let gains = self.charts.gains(ante_in(query)?);
        let missing =
            "계산기가 쓸 파일이 없습니다. 앱 폴더의 charts/all-in에 넣고 프로그램을 다시 켜 주세요";
        gains.cloned().ok_or(Refusal(missing.into()))
    }

    /// 시작 레인지가 어림한 표에서 오는지.
    fn is_guessed(&self, start: &Start) -> bool {
        matches!(start, Start::Preflop { stack, .. } if !self.tables.is_solved(*stack))
    }

    fn spot(&self, request: &SpotRequest) -> Result<SpotConfig, Refusal> {
        let spot = SpotConfig {
            board: parse_cards(&request.board)?,
            bet_tree: match request.sizes {
                Sizes::One => BetTree::reduced(),
                Sizes::Two => BetTree::default(),
            },
            target_exploitability: request.target,
            threads: if request.quiet { quiet_threads() } else { 0 },
            ..SpotConfig::default()
        };
        if request.target.is_nan() || request.target <= 0.0 {
            return Err(Refusal("목표 오차는 0보다 커야 합니다".into()));
        }
        match &request.start {
            Start::Preflop { stack, entry } => {
                let table = self.tables.at(*stack)?;
                let entry = FlopEntry::from(*entry);
                let start = table
                    .start(entry)
                    .ok_or("이 스택에서는 나올 수 없는 상황입니다")?;
                if start.reach < RAREST_START {
                    return Err(Refusal(format!(
                        "{stack}bb에서는 이 상황이 거의 나오지 않아 풀 수 없습니다. 다른 상황을 골라 주세요"
                    )));
                }
                Ok(SpotConfig {
                    oop_range: start.bb,
                    ip_range: start.sb,
                    starting_pot: start.flop.pot,
                    effective_stack: start.flop.effective_stack,
                    previous_aggressor: match entry {
                        FlopEntry::LimpCheck => None,
                        FlopEntry::RaiseCall => Some(Player::Ip),
                        FlopEntry::LimpRaiseCall | FlopEntry::ThreeBetCall => Some(Player::Oop),
                    },
                    ..spot
                })
            }
            Start::Custom {
                oop,
                ip,
                pot,
                stack,
                aggressor,
            } => {
                let range = |name: &str, text: &str| {
                    text.parse::<Range>()
                        .map_err(|error| Refusal(format!("{name} 레인지: {error}")))
                };
                Ok(SpotConfig {
                    oop_range: range("먼저 행동하는 쪽", oop)?,
                    ip_range: range("나중에 행동하는 쪽", ip)?,
                    starting_pot: *pot,
                    effective_stack: *stack,
                    previous_aggressor: aggressor.map(Player::from),
                    ..spot
                })
            }
        }
    }
}

impl From<Entry> for FlopEntry {
    fn from(entry: Entry) -> FlopEntry {
        match entry {
            Entry::LimpCheck => FlopEntry::LimpCheck,
            Entry::LimpRaiseCall => FlopEntry::LimpRaiseCall,
            Entry::RaiseCall => FlopEntry::RaiseCall,
            Entry::ThreeBetCall => FlopEntry::ThreeBetCall,
        }
    }
}

impl From<FlopEntry> for Entry {
    fn from(entry: FlopEntry) -> Entry {
        match entry {
            FlopEntry::LimpCheck => Entry::LimpCheck,
            FlopEntry::LimpRaiseCall => Entry::LimpRaiseCall,
            FlopEntry::RaiseCall => Entry::RaiseCall,
            FlopEntry::ThreeBetCall => Entry::ThreeBetCall,
        }
    }
}

/// 저장해 둔 판을 가리키는 요청.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Named {
    id: String,
}

impl From<Side> for Player {
    fn from(side: Side) -> Player {
        match side {
            Side::Oop => Player::Oop,
            Side::Ip => Player::Ip,
        }
    }
}

fn side_index(side: Side) -> usize {
    match side {
        Side::Oop => 0,
        Side::Ip => 1,
    }
}

/// 화면이 돌려준 두 사람의 패. 서로나 깔린 카드와 겹치면 거절한다.
fn read_hands(spot: &SpotConfig, hands: &[String; 2], path: &str) -> Result<[Combo; 2], Refusal> {
    let mut seen: CardSet = practice::board_at(spot, path).into_iter().collect();
    let mut read = |text: &String| {
        let cards = parse_cards(text).ok()?;
        let [a, b] = cards[..] else { return None };
        let hand = Combo::new(a, b).filter(|hand| !hand.overlaps(seen))?;
        seen.insert(a);
        seen.insert(b);
        Some(hand)
    };
    match (read(&hands[0]), read(&hands[1])) {
        (Some(oop), Some(ip)) => Ok([oop, ip]),
        _ => Err(Refusal("두 사람의 패를 읽을 수 없습니다".into())),
    }
}

/// 연습에서 내가 고를 차례. 내 패의 행동별 비율과 EV를 함께 준다.
fn decision_json(details: &NodeDetails, hand: Combo) -> Value {
    let strategy = &details.strategy;
    let mine = strategy
        .combos
        .iter()
        .zip(&details.action_evs)
        .find(|(combo, _)| combo.combo == hand);
    // 시작할 때 들고 있던 패 가운데 전략대로 여기까지 오는 몫. 작으면 드문 상황이라 덜 정확하다.
    let sum = |value: fn(&gto_solver::ComboStrategy) -> f32| -> f64 {
        strategy.combos.iter().map(|c| f64::from(value(c))).sum()
    };
    json!({
        "actions": strategy.actions.iter().map(Action::to_string).collect::<Vec<_>>(),
        "frequencies": mine.map(|(combo, _)| &combo.frequencies),
        "evs": mine.map(|(_, evs)| evs),
        "equity": mine.and_then(|(combo, _)| combo.equity),
        "share": sum(|c| c.reach) / sum(|c| c.weight),
    })
}

/// 연습하던 판의 끝. 승자와 족보는 먼저 하는 쪽부터 0과 1로 적는다.
fn ending_json(ending: &Ending) -> Value {
    json!({
        "board": ending.board.iter().map(ToString::to_string).collect::<Vec<_>>(),
        "winner": ending.winner.map(|player| match player { Player::Oop => 0, Player::Ip => 1 }),
        "categories": ending.categories.map(|both| both.map(category_name)),
        "results": ending.results,
    })
}

fn category_name(category: HandCategory) -> &'static str {
    match category {
        HandCategory::HighCard => "하이카드",
        HandCategory::OnePair => "원페어",
        HandCategory::TwoPair => "투페어",
        HandCategory::Trips => "트리플",
        HandCategory::Straight => "스트레이트",
        HandCategory::Flush => "플러시",
        HandCategory::FullHouse => "풀하우스",
        HandCategory::Quads => "포카드",
        HandCategory::StraightFlush => "스트레이트 플러시",
    }
}

/// `path`의 행동마다, 그 뒤가 상대의 결정(`decision`)인지, 다음 카드(`card`)인지, 끝(`over`)인지.
fn next_steps(
    spot: &SpotConfig,
    path: &str,
    details: &NodeDetails,
) -> Result<Vec<&'static str>, Refusal> {
    let after = |action: &Action| {
        let to = match path {
            "" => action.to_string(),
            path => format!("{path}/{action}"),
        };
        Ok(match check_node_path(spot, &to)? {
            Ok(()) => "decision",
            Err(PathError::AwaitingCard { .. }) => "card",
            Err(_) => "over",
        })
    };
    details.strategy.actions.iter().map(after).collect()
}

/// 조용히 풀 때의 스레드 수. 논리 코어의 넷에 하나다.
fn quiet_threads() -> usize {
    std::thread::available_parallelism().map_or(1, |cores| (cores.get() / 4).max(1))
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 화면이 쓰는 플랍 전 표. 시작 패마다의 값은 `[도달, [행동별 빈도], [행동별 손익]]`이다. 손익은 카드를 받기
/// 전의 칩을 0으로 둔 것이다. 플랍은 풀 수 없을 만큼 드물면 `reach`가 `null`이다.
fn table_json(table: &Table) -> Value {
    let decisions = table.game.decisions().iter().zip(&table.decisions);
    let decisions: serde_json::Map<String, Value> = decisions
        .map(|(known, decision)| {
            let hands = HandClass::all().zip(&decision.hands);
            let hands: serde_json::Map<String, Value> = hands
                .map(|(class, hand)| {
                    let frequencies: Vec<f64> =
                        hand.frequencies.iter().copied().map(short).collect();
                    let evs: Vec<_> = hand.action_evs.iter().map(|ev| ev.map(short)).collect();
                    (class.to_string(), json!([hand.reach, frequencies, evs]))
                })
                .collect();
            let averages = decision.average_frequencies.iter().copied();
            let value = json!({
                "player": known.player.to_string(),
                "reach": decision.reach,
                "actions": known.actions.iter().map(ToString::to_string).collect::<Vec<_>>(),
                "frequencies": averages.map(short).collect::<Vec<_>>(),
                "hands": hands,
            });
            (known.path.clone(), value)
        })
        .collect();
    let flops: serde_json::Map<String, Value> = table
        .flops()
        .map(|(flop, reach)| {
            let value = json!({
                "entry": Entry::from(flop.entry),
                "pot": flop.pot,
                "reach": (reach >= RAREST_START).then_some(reach),
            });
            (flop.path.clone(), value)
        })
        .collect();
    let (guessed, converged, loss) = match table.origin {
        Origin::Guessed => (true, false, None),
        Origin::Solved { converged, loss_bb } => (false, converged, loss_bb),
    };
    json!({
        "stack": table.game.starting_stack(),
        "guessed": guessed,
        "converged": converged,
        "loss": loss,
        "decisions": decisions,
        "flops": flops,
    })
}

/// 소수점 아래 네 자리까지 남긴다.
fn short(value: f64) -> f64 {
    (value * 1e4).round() / 1e4
}

/// 화면이 쓰는 결정 노드. 콤보마다의 값은 `[도달, [행동별 빈도], [행동별 EV], 승률]`이다.
fn node_json(details: &NodeDetails, exploitability: f64, next: &[&str]) -> Value {
    let short = |value: f32| short(value.into());
    let strategy = &details.strategy;
    let combos: serde_json::Map<String, Value> = strategy
        .combos
        .iter()
        .zip(&details.action_evs)
        .filter(|(combo, _)| combo.reach > 0.0)
        .map(|(combo, evs)| {
            let frequencies: Vec<f64> = combo.frequencies.iter().map(|&f| short(f)).collect();
            let evs: Vec<Option<f64>> = evs.iter().map(|ev| ev.map(short)).collect();
            let equity = combo.equity.map(short);
            (
                combo.combo.to_string(),
                json!([combo.reach, frequencies, evs, equity]),
            )
        })
        .collect();
    json!({
        "player": match strategy.player { Player::Oop => 0, Player::Ip => 1 },
        "actions": strategy.actions.iter().map(Action::to_string).collect::<Vec<_>>(),
        "next": next,
        "exploitability": exploitability,
        "frequencies": strategy.average_frequencies.iter().map(|&f| short(f)).collect::<Vec<_>>(),
        "combos": combos,
    })
}

/// 주소의 `?` 다음에서 `name`의 값. 없으면 빈 문자열이고, 읽을 수 없으면 `None`이다.
fn parameter(query: &str, name: &str) -> Option<String> {
    let value = query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .find_map(|(key, value)| (key == name).then_some(value));
    percent_decode(value.unwrap_or(""))
}

/// `%3A`처럼 적은 글자를 되돌린다. 잘못 적었으면 `None`이다.
fn percent_decode(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let [first, tail @ ..] = rest {
        if *first == b'%' {
            let [high, low, tail @ ..] = tail else {
                return None;
            };
            let digit = |byte: u8| (byte as char).to_digit(16);
            bytes.push((digit(*high)? * 16 + digit(*low)?) as u8);
            rest = tail;
        } else {
            bytes.push(*first);
            rest = tail;
        }
    }
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// 시험마다 다른 곳에 저장하고, 끝나면 지운다.
    struct Bench {
        api: Api,
        folder: std::path::PathBuf,
    }

    impl std::ops::Deref for Bench {
        type Target = Api;

        fn deref(&self) -> &Api {
            &self.api
        }
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }

    fn bench(name: &str, memory_limit: u64) -> Bench {
        let name = format!("solve-app-api-{name}-{}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        Bench {
            api: Api::new(
                memory_limit,
                Library::new(folder.clone()),
                Tables::default(),
                Charts::default(),
                Records::new(folder.join("records.jsonl")),
            ),
            folder,
        }
    }

    fn river(target: f64) -> Value {
        json!({
            "board": "Ks7d2c5h9s",
            "start": {
                "kind": "custom", "oop": "22+,A2s+,ATo+", "ip": "55+,A8s+,AJo+",
                "pot": 10.0, "stack": 40.0, "aggressor": null,
            },
            "target": target,
        })
    }

    fn post(api: &Api, path: &str, body: &Value) -> Reply {
        api.handle("POST", path, "", body.to_string().as_bytes())
    }

    fn finish(api: &Api) -> Value {
        let started = Instant::now();
        loop {
            let status = api.handle("GET", "status", "", b"").body;
            if status["progress"]["state"] == "finished" {
                return status;
            }
            assert!(started.elapsed() < Duration::from_secs(60), "{status}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_spot_is_solved_and_walked_through() {
        let api = bench("solved", 1 << 30);
        assert_eq!(api.handle("GET", "status", "", b"").body, Value::Null);
        let reply = post(&api, "solve", &river(0.002));
        assert_eq!(reply.status, 200, "{reply:?}");
        let status = finish(&api);
        assert_eq!(status["request"]["board"], "Ks7d2c5h9s");
        assert_eq!(status["pot"], 10.0);
        assert!(status["progress"]["exploitability"].as_f64().unwrap() <= 0.002);

        let root = api.handle("GET", "node", "path=", b"").body;
        assert_eq!(root["player"], 0);
        assert_eq!(root["exploitability"], status["progress"]["exploitability"]);
        assert_eq!(root["actions"], json!(["check", "bet75", "allin"]));
        assert_eq!(root["next"], json!(["decision", "decision", "decision"]));
        // 보드와 겹치는 콤보는 없다.
        assert!(root["combos"]["AsKs"].is_null());
        let [reach, frequencies, evs, equity] = &root["combos"]["AhAd"].as_array().unwrap()[..]
        else {
            panic!("네 가지 값이 있다");
        };
        assert_eq!(reach, 1.0);
        let total: f64 = frequencies
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f.as_f64().unwrap())
            .sum();
        assert!((total - 1.0).abs() < 1e-3);
        assert_eq!(evs.as_array().unwrap().len(), 3);
        assert!(equity.as_f64().unwrap() > 0.5);

        let facing = api.handle("GET", "node", "path=check%2Fbet75", b"").body;
        assert_eq!(facing["player"], 0);
        assert_eq!(facing["actions"], json!(["fold", "call", "raise3"]));
        assert_eq!(facing["next"][0], "over");
        assert_eq!(facing["next"][1], "over");
        assert_eq!(api.handle("GET", "node", "path=bet1", b"").status, 400);
        assert_eq!(api.handle("GET", "node", "path=%zz", b"").status, 400);

        // 목표를 낮춰 더 푼다.
        assert_eq!(
            post(&api, "resume", &json!({ "target": 0.001 })).status,
            200
        );
        let status = finish(&api);
        assert!(status["progress"]["exploitability"].as_f64().unwrap() <= 0.001);
    }

    /// 다 푼 판은 저장되고, 나중에 열면 같은 전략이 나온다.
    #[test]
    fn a_finished_spot_is_saved_and_opened_again() {
        let api = bench("saved", 1 << 30);
        assert_eq!(api.handle("GET", "library", "", b"").body, json!([]));
        let mut request = river(0.01);
        request["board"] = "Ks7d2c5h".into();
        assert_eq!(post(&api, "solve", &request).status, 200);
        assert_eq!(finish(&api)["saveError"], Value::Null);
        let solved = api.handle("GET", "node", "path=check/bet75", b"").body;
        let live = api.bench.node("check/bet75").unwrap().0.strategy;

        let list = api.handle("GET", "library", "", b"").body;
        assert_eq!(list.as_array().unwrap().len(), 1);
        assert_eq!(list[0]["request"]["board"], "Ks7d2c5h");
        let id = json!({ "id": list[0]["id"] });
        let status = post(&api, "open", &id).body;
        assert_eq!(status["progress"]["state"], "saved");
        assert_eq!(status["pot"], 10.0);
        let saved = api.handle("GET", "node", "path=check/bet75", b"").body;
        assert_eq!(saved["player"], 0);
        for key in ["player", "actions", "next", "exploitability"] {
            assert_eq!(saved[key], solved[key], "{key}");
        }
        // 저장본은 작업대의 답과 거의 같다.
        for node in [&saved, &solved] {
            let shown = node["frequencies"][0].as_f64().unwrap();
            let live = f64::from(live.average_frequencies[0]);
            assert!((shown - live).abs() < 0.005, "{shown} {live}");
        }
        let card = api.handle("GET", "node", "path=check/check", b"").body;
        assert_eq!(card, json!({ "card": "river" }));
        let river = api.handle("GET", "node", "path=check/check/river:9s", b"");
        assert_eq!(river.status, 200, "{river:?}");
        // 저장해 둔 판은 이어서 풀 수 없다.
        assert_eq!(
            post(&api, "resume", &json!({ "target": 0.001 })).status,
            400
        );

        assert_eq!(post(&api, "delete", &id).body, json!([]));
        assert_eq!(post(&api, "open", &id).status, 400);
        assert_eq!(post(&api, "open", &json!({ "id": "../x" })).status, 400);
    }

    /// 연습에서 내린 결정은 남고, 지우라고 하면 없어진다.
    #[test]
    fn practice_decisions_are_recorded() {
        let api = bench("records", 1 << 30);
        let all = || api.handle("GET", "records", "", b"").body;
        assert_eq!(all(), json!([]));
        let decision = json!({
            "at": 1, "place": { "kind": "preflop", "stack": 10.0, "path": "limp" },
            "hand": "Ah5h", "action": "raise3bb", "loss": 0.25,
        });
        assert_eq!(post(&api, "record", &decision).status, 200);
        assert_eq!(all(), json!([decision]));
        for (name, value) in [
            ("hand", json!("AhAh")),
            ("hand", json!("Ah")),
            ("loss", json!(-0.1)),
            ("loss", json!(null)),
            ("place", json!({ "kind": "preflop", "stack": 10.0 })),
            ("other", json!(1)),
        ] {
            let mut wrong = decision.clone();
            wrong[name] = value;
            assert_eq!(post(&api, "record", &wrong).status, 400, "{wrong}");
        }
        assert_eq!(all(), json!([decision]));
        let mut table = decision.clone();
        table["place"] = json!({
            "kind": "table", "players": 9, "stack": 10.0, "ante": 1.0, "path": "fold/allin",
        });
        assert_eq!(post(&api, "record", &table).status, 200);
        assert_eq!(all(), json!([decision, table]));
        // 앤티를 적지 않던 때의 기록은 앤티가 없는 것으로 읽는다.
        let mut old = table.clone();
        old["place"].as_object_mut().unwrap().remove("ante");
        assert_eq!(post(&api, "record", &old).status, 200);
        old["place"]["ante"] = json!(0.0);
        assert_eq!(all(), json!([decision, table, old]));
        assert_eq!(post(&api, "forget", &json!({})).body, json!([]));
        assert_eq!(all(), json!([]));
    }

    /// 저장할 수 없어도 답은 볼 수 있고, 왜 저장하지 못했는지 알려 준다.
    #[test]
    fn a_spot_that_cannot_be_saved_is_still_shown() {
        let api = bench("unsaved", 1 << 30);
        std::fs::write(&api.folder, "폴더가 아닌 파일").unwrap();
        post(&api, "solve", &river(0.01));
        let status = finish(&api);
        assert_eq!(status["progress"]["state"], "finished");
        assert!(status["saveError"].is_string(), "{status}");
        assert_eq!(api.handle("GET", "node", "path=", b"").status, 200);
        assert_eq!(api.handle("GET", "library", "", b"").body, json!([]));
        std::fs::remove_file(&api.folder).unwrap();
    }

    /// 내가 늘 가장 자주 하는 행동을 골라 판이 끝날 때까지 친다. 저장해 둔 판에서도 된다.
    #[test]
    fn a_practice_hand_is_played_to_the_end() {
        let api = bench("practice", 1 << 30);
        assert_eq!(
            post(&api, "practice", &json!({ "hero": "oop" })).status,
            400
        );
        let mut request = river(0.02);
        request["board"] = "Ks7d2c5h".into();
        post(&api, "solve", &request);
        finish(&api);
        let list = api.handle("GET", "library", "", b"").body;
        let mut decisions = 0;
        for number in 0..40 {
            if number == 20 {
                assert_eq!(
                    post(&api, "open", &json!({ "id": list[0]["id"] })).status,
                    200
                );
            }
            let hero = ["oop", "ip"][number % 2];
            let mut turn = post(&api, "practice", &json!({ "hero": hero }));
            loop {
                assert_eq!(turn.status, 200, "{turn:?}");
                let Reply { body, .. } = &turn;
                let path = body["path"].as_str().unwrap();
                let Some(decision) = body.get("decision") else {
                    break;
                };
                decisions += 1;
                let frequencies = decision["frequencies"].as_array().unwrap();
                let actions = decision["actions"].as_array().unwrap();
                assert_eq!(frequencies.len(), actions.len());
                assert_eq!(decision["evs"].as_array().unwrap().len(), actions.len());
                assert!(decision["share"].as_f64().unwrap() > 0.0);
                let most = (0..actions.len())
                    .max_by(|&a, &b| {
                        let of = |i: usize| frequencies[i].as_f64().unwrap();
                        of(a).total_cmp(&of(b))
                    })
                    .unwrap();
                let action = actions[most].as_str().unwrap();
                let path = format!("{path}/{action}");
                turn = post(
                    &api,
                    "practice",
                    &json!({ "hero": hero, "hands": body["hands"], "path": path.trim_start_matches('/') }),
                );
            }
            let over = &turn.body["over"];
            let results: Vec<f64> = serde_json::from_value(over["results"].clone()).unwrap();
            assert!((results[0] + results[1] - 10.0).abs() < 1e-9, "{over}");
            if !over["categories"].is_null() {
                assert_eq!(over["board"].as_array().unwrap().len(), 5);
            }
        }
        assert!(decisions > 20, "{decisions}");

        let refused = |hands: [&str; 2], path: &str| {
            let body = json!({ "hero": "oop", "hands": hands, "path": path });
            assert_eq!(
                post(&api, "practice", &body).status,
                400,
                "{hands:?} {path}"
            );
        };
        refused(["AsAd", "AsQs"], "");
        refused(["KsKd", "QdQh"], "");
        refused(["AsA", "QdQh"], "");
        refused(["AsAd", "QdQh"], "check/check/river:Qd");
        refused(["AsAd", "QdQh"], "check/jump");
    }

    #[test]
    fn a_turn_card_is_asked_for() {
        let api = bench("turn", 1 << 30);
        let mut request = river(0.05);
        request["board"] = "Ks7d2c5h".into();
        assert_eq!(post(&api, "solve", &request).status, 200);
        finish(&api);
        let next = api.handle("GET", "node", "path=check", b"").body["next"].clone();
        assert_eq!(next[0], "card");
        let card = api.handle("GET", "node", "path=check/check", b"").body;
        assert_eq!(card, json!({ "card": "river" }));
        let river = api.handle("GET", "node", "path=check/check/river:9s", b"");
        assert_eq!(river.status, 200, "{river:?}");
    }

    #[test]
    fn preflop_situations_give_the_ranges_and_chips() {
        let api = bench("preflop", 1 << 40);
        let request = |stack: f64, entry: &str| {
            json!({
                "board": "Ks7d2c",
                "start": { "kind": "preflop", "stack": stack, "entry": entry },
                "target": 0.005,
            })
        };
        let reply = post(&api, "estimate", &request(25.0, "raiseCall"));
        assert_eq!(reply.status, 200, "{reply:?}");
        // 두 사람이 2bb씩 낸 뒤에 남은 칩이다.
        assert_eq!(reply.body["stack"], 23.0);
        assert!(reply.body["memoryBytes"].as_u64().unwrap() > 100 << 20);
        let two = {
            let mut request = request(25.0, "raiseCall");
            request["sizes"] = "two".into();
            post(&api, "estimate", &request).body["memoryBytes"].as_u64()
        };
        assert!(two.unwrap() > 2 * reply.body["memoryBytes"].as_u64().unwrap());

        // 25bb에서 3벳에 콜하는 일은 거의 없어 레인지를 알 수 없다.
        let rare = post(&api, "estimate", &request(25.0, "threeBetCall"));
        assert!(
            rare.body["error"]
                .as_str()
                .unwrap()
                .contains("거의 나오지 않아")
        );

        let spot: SpotRequest = serde_json::from_value(request(25.0, "limpRaiseCall")).unwrap();
        let spot = api.spot(&spot).ok().unwrap();
        assert_eq!(spot.previous_aggressor, Some(Player::Oop));
        assert_eq!((spot.starting_pot, spot.effective_stack), (6.0, 22.0));
        // 레이즈한 BB의 레인지가 콜한 SB의 레인지보다 좁다.
        let [bb, sb] = [&spot.oop_range, &spot.ip_range].map(|range| range.iter().count());
        assert!(0 < bb && bb < sb && sb < 1326, "{bb} {sb}");
    }

    #[test]
    fn a_preflop_table_is_shown() {
        let api = bench("table", 1 << 30);
        let stacks = api.handle("GET", "stacks", "", b"").body;
        assert_eq!(stacks[1], json!({ "stack": 15.0, "guessed": true }));
        for query in ["stack=x", "stack=0", ""] {
            assert_eq!(api.handle("GET", "preflop", query, b"").status, 400);
        }

        let table = api.handle("GET", "preflop", "stack=25", b"").body;
        assert_eq!(
            (&table["guessed"], &table["stack"]),
            (&json!(true), &json!(25.0))
        );
        let first = &table["decisions"][""];
        assert_eq!(first["player"], "sb");
        assert!((first["reach"].as_f64().unwrap() - 1.0).abs() < 1e-9);
        assert_eq!(
            first["actions"],
            json!(["fold", "limp", "raise2bb", "allin"])
        );
        assert_eq!(first["hands"].as_object().unwrap().len(), HandClass::COUNT);
        // 가장 약한 패를 버리면 낸 0.5bb를 잃고, AA로 버리는 일은 없다.
        assert_eq!(first["hands"]["72o"][2][0], -0.5);
        assert_eq!(first["hands"]["AA"][1][0], 0.0);
        assert_eq!(table["decisions"]["limp/raise3bb"]["player"], "sb");

        let raise_call = &table["flops"]["raise2bb/call"];
        assert_eq!(
            (&raise_call["entry"], &raise_call["pot"]),
            (&json!("raiseCall"), &json!(4.0))
        );
        let reach = raise_call["reach"].as_f64().unwrap();
        assert!((0.01..0.5).contains(&reach), "{raise_call}");
        // 25bb에서 3벳에 콜하는 일은 거의 없다.
        assert!(table["flops"]["raise2bb/raise6bb/call"]["reach"].is_null());
    }

    #[test]
    fn a_chart_of_a_full_table_is_given_as_it_is() {
        let mut api = bench("charts", 1 << 20);
        let chart = crate::charts::tests::chart(9, 10.0);
        let folder = api.folder.join("charts");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("nine.json"), chart.to_string()).unwrap();
        let gains = crate::charts::tests::gains(1.0);
        std::fs::create_dir_all(folder.join("all-in")).unwrap();
        std::fs::write(folder.join("all-in/1.json"), gains.to_string()).unwrap();
        api.api.charts = Charts::read(&folder).0;
        let listed = api.handle("GET", "charts", "", b"").body;
        assert_eq!(
            listed,
            json!([{ "players": 9, "stack": 10.0, "ante": 0.0 }])
        );
        let given = api.handle("GET", "chart", "players=9&stack=10", b"");
        assert_eq!((given.status, given.body), (200, chart));
        let given = api.handle("GET", "chart", "players=9&stack=10&ante=0", b"");
        assert_eq!(given.status, 200);
        for query in [
            "players=9&stack=15",
            "players=9&stack=10&ante=1",
            "players=9&stack=10&ante=x",
            "players=x&stack=10",
            "stack=10",
            "",
        ] {
            assert_eq!(api.handle("GET", "chart", query, b"").status, 400);
        }
        let given = api.handle("GET", "all-in", "ante=1", b"");
        assert_eq!((given.status, given.body), (200, gains));
        for query in ["", "ante=0", "ante=x"] {
            assert_eq!(api.handle("GET", "all-in", query, b"").status, 400);
        }
    }

    #[test]
    fn mistakes_are_explained() {
        let api = bench("mistakes", 1 << 20);
        let mut request = river(0.01);
        request["start"]["oop"] = "22+,XX".into();
        let reply = post(&api, "solve", &request);
        assert_eq!(reply.status, 400);
        assert!(
            reply.body["error"]
                .as_str()
                .unwrap()
                .starts_with("먼저 행동하는 쪽 레인지:")
        );

        let mut large = river(0.01);
        large["board"] = "Ks7d2c".into();
        let reply = post(&api, "solve", &large);
        assert!(reply.body["error"].as_str().unwrap().contains("메모리"));
        assert_eq!(post(&api, "solve", &river(0.0)).status, 400);
        assert_eq!(post(&api, "solve", &json!({ "board": 1 })).status, 400);
        assert_eq!(post(&api, "stop", &json!({})).status, 400);
        assert_eq!(api.handle("GET", "node", "path=", b"").status, 400);
        assert_eq!(api.handle("GET", "nothing", "", b"").status, 404);
        assert_eq!(api.handle("GET", "solve", "", b"").status, 404);
    }
}
