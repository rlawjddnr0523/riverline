//! 스팟 풀이와 결과 조회.

use std::fmt;
use std::time::{Duration, Instant};

use rayon::{ThreadPool, ThreadPoolBuilder};

use crate::board::{Board, unseen};
use crate::card::{Card, CardSet};
use crate::combo::Combo;
use crate::dcfr::{self, Discount, Pass};
use crate::exploitability::{Play, exploitability, node_values};
use crate::memory;
use crate::spot::{Player, Spot, SpotConfig, SpotError};
use crate::symmetry::Suits;
use crate::tree::{Action, Decision, Layout, Node, TreeSize, game_tree};
use crate::values::{dot, product, zeros};

/// exploitability는 순회 두 번만큼 비싸서 매 반복이 아니라 이 간격마다 계산한다.
const CHECK_INTERVAL: u32 = 10;

/// 스팟을 DCFR로 푼다. 목표 exploitability 이하가 되거나 최대 반복 횟수에 닿으면 멈춘다.
pub fn solve(config: &SpotConfig) -> Result<Solution, SpotError> {
    solve_with_progress(config, |_, _| {})
}

/// [`solve`]와 같고, exploitability를 계산할 때마다 `progress`에 반복 횟수와 그 값을 알린다.
/// 마지막 호출의 값이 결과의 값이다.
pub fn solve_with_progress(
    config: &SpotConfig,
    mut progress: impl FnMut(u32, f64),
) -> Result<Solution, SpotError> {
    solve_observed(config, |event| {
        if let Progress::Checked {
            iterations,
            exploitability,
            ..
        } = event
        {
            progress(iterations, exploitability);
        }
    })
}

/// 풀이 중에 일어난 일.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Progress<'a> {
    /// 반복 하나를 마쳤다. `iterations`는 지금까지 마친 횟수다.
    Iterated { iterations: u32 },
    /// exploitability를 계산했다. 같은 반복의 [`Progress::Iterated`] 다음에 온다.
    Checked {
        iterations: u32,
        exploitability: f64,
        /// 지금까지의 평균 전략으로 본 첫 선택.
        first_choice: &'a FirstChoice,
    },
}

/// 루트에서 내려가며 처음으로 행동을 둘 이상 고를 수 있는 결정의 평균 전략. 동크 벳이 막혀
/// OOP가 체크만 할 수 있으면 그다음 IP의 결정이다.
#[derive(Clone, PartialEq, Debug)]
pub struct FirstChoice {
    pub player: Player,
    pub actions: Vec<Action>,
    /// [`NodeStrategy::average_frequencies`]와 같다.
    pub average_frequencies: Vec<f32>,
    /// 콤보마다의 액션 빈도. `actions`와 같은 순서다.
    pub combos: Vec<(Combo, Vec<f32>)>,
}

/// [`solve`]와 같고, 반복을 마칠 때마다와 exploitability를 계산할 때마다 `observe`에 알린다.
pub fn solve_observed(
    config: &SpotConfig,
    mut observe: impl FnMut(Progress<'_>),
) -> Result<Solution, SpotError> {
    let started = Instant::now();
    let spot = Spot::new(config)?;
    let layout = spot.layout();
    let runouts = spot.runouts(&layout);
    let board = Board::new(spot.board, layout.union(), &runouts);
    let oop = spot.initial_reach(&layout, Player::Oop);
    let ip = spot.initial_reach(&layout, Player::Ip);
    let mut root: Node = game_tree(
        &spot.bet_tree,
        spot.stack,
        spot.board,
        spot.previous_aggressor,
        &runouts,
    );

    let pool = thread_pool(spot.threads);

    let mut values = zeros(layout.union().len());
    let mut iterations = 0;
    let mut update_time = Duration::ZERO;
    let exploitability = loop {
        iterations += 1;
        let discount = Discount::at(iterations);
        let update_started = Instant::now();
        pool.install(|| {
            for (hero, own, opponent) in [(Player::Oop, &oop, &ip), (Player::Ip, &ip, &oop)] {
                let pass = Pass {
                    layout: &layout,
                    hero,
                    discount,
                };
                dcfr::update(&mut root, &board, pass, own, opponent, &mut values);
            }
        });

        update_time += update_started.elapsed();
        observe(Progress::Iterated { iterations });

        let is_last = iterations == spot.max_iterations;
        if is_last || iterations % CHECK_INTERVAL == 0 {
            let exploitability = pool.install(|| exploitability(&root, &board, &layout, &oop, &ip));
            observe(Progress::Checked {
                iterations,
                exploitability,
                first_choice: &first_choice(&root, &board, &layout, &spot),
            });
            if is_last || exploitability <= spot.target_exploitability {
                break exploitability;
            }
        }
    };

    Ok(Solution {
        root,
        board,
        pool,
        layout,
        spot,
        exploitability,
        iterations,
        solve_time: started.elapsed(),
        iteration_time: update_time / iterations,
        peak_memory_bytes: memory::peak_bytes(),
    })
}

/// 트리를 순회하는 스레드의 스택 크기. 재귀로 순회하는 데다 기다리는 스레드가 다른 작업을 받아
/// 더 깊어질 수 있어 기본값 2MB보다 넉넉히 둔다.
const STACK_SIZE: usize = 16 << 20;

fn thread_pool(threads: usize) -> ThreadPool {
    ThreadPoolBuilder::new()
        .num_threads(threads)
        .stack_size(STACK_SIZE)
        .build()
        .expect("운영체제가 풀이 스레드를 만들지 못했습니다")
}

/// [`FirstChoice`]를 만든다. 트리를 순회하지 않아 반복에 비하면 거의 시간이 들지 않는다.
fn first_choice(root: &Node, board: &Board, layout: &Layout, spot: &Spot) -> FirstChoice {
    let mut node = root;
    let decision = loop {
        let Node::Decision(decision) = node else {
            unreachable!("첫 스트리트에는 둘 이상 고를 수 있는 결정이 있다");
        };
        // 고를 것이 하나뿐인 결정은 빈도가 1이라 도달 확률을 바꾸지 않는다. 체크만 할 수
        // 있는 것은 OOP의 첫 차례뿐이고, 그다음 IP는 언제나 벳을 고를 수 있거나 체크한다.
        match decision.children.as_slice() {
            [only @ Node::Decision(_)] => node = only,
            _ => break decision,
        }
    };
    let player = decision.player;
    let width = layout.union().len();
    let slots = layout.slots(player);
    let mut frequencies = zeros(decision.actions.len() * width);
    decision
        .strategy_sum
        .frequencies(decision.actions.len(), slots, width, &mut frequencies);
    let opponent = match player {
        Player::Oop => Player::Ip,
        Player::Ip => Player::Oop,
    };
    let mut compatible = zeros(width);
    board.compatible_reach(&spot.initial_reach(layout, opponent), &mut compatible);
    let mut pairs = zeros(width);
    product(&spot.initial_reach(layout, player), &compatible, &mut pairs);
    FirstChoice {
        player,
        actions: decision.actions.clone(),
        average_frequencies: weighted_frequencies(&frequencies, &pairs),
        combos: spot
            .range(player)
            .iter()
            .zip(slots)
            .map(|(&(combo, _), &slot)| {
                let row = frequencies.chunks_exact(width).map(|row| row[slot] as f32);
                (combo, row.collect())
            })
            .collect(),
    }
}

/// 콤보마다 `weights`로 가중한 액션별 평균 빈도. 가중치 합이 0이면 모두 0이다. `frequencies`는
/// 길이가 `weights`와 같은 배열을 액션 순서로 이어 붙인 것이다.
fn weighted_frequencies(frequencies: &[f64], weights: &[f64]) -> Vec<f32> {
    let total: f64 = weights.iter().sum();
    frequencies
        .chunks_exact(weights.len())
        .map(|row| {
            if total > 0.0 {
                (dot(row, weights) / total) as f32
            } else {
                0.0
            }
        })
        .collect()
}

/// `board` 다음에 카드가 깔리는 스트리트의 이름.
pub(crate) fn street_after(board: CardSet) -> &'static str {
    if board.len() == 3 { "turn" } else { "river" }
}

/// 풀이 전에 알 수 있는 게임 트리의 크기.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TreeEstimate {
    /// 결정, 찬스, 종료 노드를 모두 센 수.
    pub nodes: u64,
    pub decision_nodes: u64,
    /// 게임 트리와 보드별 콤보 목록이 쓰는 바이트 수. 프로그램 자체가 쓰는 몇 MB는 빠진다.
    pub memory_bytes: u64,
}

/// 스팟을 풀지 않고 게임 트리의 노드 수와 예상 메모리를 구한다. 트리를 만들지 않으므로 메모리에
/// 담을 수 없는 스팟에도 쓸 수 있다. 설정이 잘못됐으면 [`solve`]와 같은 오류를 낸다.
pub fn estimate(config: &SpotConfig) -> Result<TreeEstimate, SpotError> {
    let spot = Spot::new(config)?;
    let layout = spot.layout();
    let runouts = spot.runouts(&layout);
    let size: TreeSize = game_tree(
        &spot.bet_tree,
        spot.stack,
        spot.board,
        spot.previous_aggressor,
        &runouts,
    );
    let boards = Board::memory_bytes(spot.board, layout.union(), &runouts);
    Ok(TreeEstimate {
        nodes: size.nodes,
        decision_nodes: size.decision_nodes,
        memory_bytes: size.memory_bytes(&layout) + boards,
    })
}

/// 액션 경로로 노드를 찾지 못한 오류. `step`은 1부터 센 단계 번호다.
#[derive(Clone, PartialEq, Debug)]
pub enum PathError {
    /// `step`번째 단계가 그 지점에 없는 행동이다. 핸드가 이미 끝났으면 `available`은 비어 있다.
    UnknownAction {
        step: usize,
        found: String,
        available: Vec<Action>,
    },
    /// `step`번째 단계는 `<street>:<카드>`여야 하는데 아니거나, 이미 보드에 있는 카드다.
    /// `street`는 `"turn"` 또는 `"river"`다.
    ExpectedCard {
        step: usize,
        street: &'static str,
        found: String,
    },
    /// 경로는 맞지만 `step`번째 단계 다음이 `street` 카드가 깔리는 지점이라 결정이 없다.
    AwaitingCard { step: usize, street: &'static str },
    /// 경로는 맞지만 `step`번째 행동으로 핸드가 끝나 결정이 없다.
    HandOver { step: usize },
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PathError::UnknownAction {
                step,
                found,
                available,
            } => {
                write!(f, "액션 경로의 {step}번째 단계 '{found}'은(는) ")?;
                if available.is_empty() {
                    return f
                        .write_str("갈 수 없습니다. 그 앞에서 핸드가 끝나 가능한 액션이 없습니다");
                }
                let available: Vec<String> = available.iter().map(Action::to_string).collect();
                write!(f, "없는 행동입니다. 가능한 액션: {}", available.join(", "))
            }
            PathError::ExpectedCard {
                step,
                street,
                found,
            } => write!(
                f,
                "액션 경로의 {step}번째 단계 '{found}' 자리에는 보드에 없는 카드를 \
                 {street}:<카드> 형식으로 적어야 합니다"
            ),
            PathError::AwaitingCard { step, street } => write!(
                f,
                "액션 경로의 {step}번째 단계 다음은 {street} 카드가 깔리는 지점입니다. \
                 {street}:<카드>를 이어서 적어 주세요"
            ),
            PathError::HandOver { step } => write!(
                f,
                "액션 경로의 {step}번째 단계에서 핸드가 끝나 결정 노드가 없습니다"
            ),
        }
    }
}

impl std::error::Error for PathError {}

/// 풀이 결과. 전략은 모두 평균 전략이다.
pub struct Solution {
    root: Node,
    /// 루트의 보드.
    board: Board,
    /// 풀 때 쓴 스레드. 노드 조회도 여기서 순회한다.
    pool: ThreadPool,
    layout: Layout,
    spot: Spot,
    exploitability: f64,
    iterations: u32,
    solve_time: Duration,
    iteration_time: Duration,
    peak_memory_bytes: Option<u64>,
}

impl Solution {
    /// 최종 exploitability. 시작 팟 대비 비율이다.
    pub fn exploitability(&self) -> f64 {
        self.exploitability
    }

    /// 멈출 때까지 돈 반복 횟수.
    pub fn iterations(&self) -> u32 {
        self.iterations
    }

    /// 총 풀이 시간. 트리 생성, 반복, exploitability 계산, 진행 상황 알림을 모두 포함한다.
    pub fn solve_time(&self) -> Duration {
        self.solve_time
    }

    /// 반복 한 번(두 플레이어의 누적값 갱신)에 걸린 평균 시간. exploitability 계산은 뺀다.
    pub fn iteration_time(&self) -> Duration {
        self.iteration_time
    }

    /// 풀이를 마쳤을 때까지 이 프로세스가 가장 많이 썼던 메모리. 같은 프로세스에서 앞서 한 일도
    /// 포함한다. 운영체제가 알려 주지 않으면 `None`이다.
    pub fn peak_memory_bytes(&self) -> Option<u64> {
        self.peak_memory_bytes
    }

    /// 루트 노드의 전략. OOP의 첫 결정이다.
    pub fn root(&self) -> NodeStrategy {
        self.node(&[]).expect("루트는 항상 결정 노드다")
    }

    /// 루트에서 `path`의 행동을 차례로 따라간 결정 노드의 결과.
    /// 없는 행동이 있거나 도착한 곳이 결정 노드가 아니면 `None`.
    /// 카드가 깔린 뒤의 노드는 [`Solution::node_at`]으로만 조회한다.
    pub fn node(&self, path: &[Action]) -> Option<NodeStrategy> {
        let mut at = self.start();
        for &action in path {
            let index = at.node.actions().iter().position(|&a| a == action)?;
            at.act(index, &self.layout);
        }
        match at.node {
            Node::Decision(decision) => Some(self.strategy(decision, &at)),
            Node::Chance(_) | Node::Terminal(_) => None,
        }
    }

    /// `check/bet75/call/turn:Kh`처럼 `/`로 구분한 액션 경로의 결정 노드 결과. 빈 문자열은
    /// 루트다. 행동의 표기는 [`Action`]을 문자열로 쓴 것이고, 턴과 리버 카드가 깔리는
    /// 지점에서는 `turn:<카드>`, `river:<카드>`를 쓴다.
    pub fn node_at(&self, path: &str) -> Result<NodeStrategy, PathError> {
        let steps = path.split('/').filter(|_| !path.is_empty());
        let mut at = self.start();
        let mut step = 0;
        for found in steps {
            step += 1;
            match at.node {
                Node::Chance(children) => {
                    let card = found
                        .strip_prefix(street_after(at.cards))
                        .and_then(|card| card.strip_prefix(':'))
                        .and_then(|card| card.parse::<Card>().ok())
                        .filter(|&card| !at.cards.contains(card))
                        .ok_or_else(|| PathError::ExpectedCard {
                            step,
                            street: street_after(at.cards),
                            found: found.to_string(),
                        })?;
                    at.deal(card, children);
                }
                _ => {
                    let actions = at.node.actions();
                    let index = actions
                        .iter()
                        .position(|a| a.to_string() == found)
                        .ok_or_else(|| PathError::UnknownAction {
                            step,
                            found: found.to_string(),
                            available: actions.to_vec(),
                        })?;
                    at.act(index, &self.layout);
                }
            }
        }
        match at.node {
            Node::Decision(decision) => Ok(self.strategy(decision, &at)),
            // 올인 뒤에는 카드만 깔리므로 카드를 더 적어도 결정 노드가 없다.
            Node::Chance(_) if !at.node.has_decision() => Err(PathError::HandOver { step }),
            Node::Chance(_) => Err(PathError::AwaitingCard {
                step,
                street: street_after(at.cards),
            }),
            Node::Terminal(_) => Err(PathError::HandOver { step }),
        }
    }

    /// 액션 순서로 이어 붙인 콤보별 평균 전략.
    fn average_strategy(&self, decision: &Decision) -> Vec<f64> {
        let actions = decision.actions.len();
        let width = self.layout.union().len();
        let mut strategy = zeros(actions * width);
        decision.strategy_sum.frequencies(
            actions,
            self.layout.slots(decision.player),
            width,
            &mut strategy,
        );
        strategy
    }

    fn start(&self) -> Location<'_> {
        Location {
            node: &self.root,
            board: &self.board,
            cards: self.spot.board,
            suits: Suits::UNCHANGED,
            slots: (0..self.layout.union().len()).collect(),
            oop_reach: self.spot.initial_reach(&self.layout, Player::Oop),
            ip_reach: self.spot.initial_reach(&self.layout, Player::Ip),
        }
    }

    /// `at`은 `decision`이 있는 지점이다. 보드와 겹치는 콤보는 결과에서 뺀다.
    ///
    /// 값 배열은 모두 트리의 수트로 계산하고, 콤보의 결과를 꺼낼 때만 `at.slots`로 바꾼다.
    fn strategy(&self, decision: &Decision, at: &Location) -> NodeStrategy {
        let player = decision.player;
        let (reach, opponent_reach) = match player {
            Player::Oop => (&at.oop_reach, &at.ip_reach),
            Player::Ip => (&at.ip_reach, &at.oop_reach),
        };
        let (reach, opponent_reach) = (at.in_tree(reach), at.in_tree(opponent_reach));
        let frequencies = self.average_strategy(decision);
        let width = self.layout.union().len();

        let mut compatible = zeros(width);
        at.board.compatible_reach(&opponent_reach, &mut compatible);
        let mut values = zeros(width);
        let (node, board) = (at.node, at.board);
        self.pool.install(|| {
            node_values(
                node,
                board,
                &self.layout,
                player,
                Play::Average,
                &opponent_reach,
                &mut values,
            );
        });
        let mut showdown = zeros(width);
        at.board
            .showdown_over_runouts(&opponent_reach, &mut showdown);

        // 콤보와 상대 콤보의 조합이 이 노드에 올 확률이다.
        let mut pairs = zeros(width);
        product(&reach, &compatible, &mut pairs);
        let combos: Vec<ComboStrategy> = self
            .spot
            .range(player)
            .iter()
            .zip(self.layout.slots(player))
            .filter(|((combo, _), _)| !combo.overlaps(at.cards))
            .map(|(&(combo, weight), &slot)| {
                let i = at.slots[slot];
                // 맞붙을 상대 콤보가 없으면 EV와 에퀴티는 정해지지 않는다.
                let against = (compatible[i] > 0.0).then_some(compatible[i]);
                // 노드 가치는 시작 팟의 절반을 낸 것으로 보고 손익을 센다. 여기에 그 절반과
                // 그 뒤에 낸 칩을 더하면, 지금 폴드할 때가 0인 EV가 된다.
                let ev = against.map(|against| {
                    let value = values[i] / against + 0.5 + decision.invested;
                    (value * self.spot.starting_pot) as f32
                });
                let equity = against.map(|against| ((showdown[i] / against + 1.0) / 2.0) as f32);
                ComboStrategy {
                    combo,
                    weight,
                    reach: reach[i] as f32,
                    frequencies: frequencies
                        .chunks_exact(width)
                        .map(|row| row[i] as f32)
                        .collect(),
                    ev,
                    equity,
                }
            })
            .collect();
        NodeStrategy {
            player,
            actions: decision.actions.clone(),
            average_frequencies: weighted_frequencies(&frequencies, &pairs),
            combos,
        }
    }
}

/// 루트에서 액션 경로를 따라 도착한 지점.
struct Location<'a> {
    node: &'a Node,
    board: &'a Board,
    /// 여기까지 깔린 카드.
    cards: CardSet,
    /// 트리에는 대표 카드만 있다. 실제로 깔린 카드의 수트를 이 순열로 바꾸면 `node`와 `board`를
    /// 만든 카드가 된다.
    suits: Suits,
    /// 값 배열의 칸마다, 그 콤보의 수트를 `suits`로 바꾼 콤보의 칸.
    slots: Vec<usize>,
    /// 시작 가중치에 여기까지의 평균 전략 빈도를 곱한 값.
    oop_reach: Vec<f64>,
    ip_reach: Vec<f64>,
}

impl<'a> Location<'a> {
    /// 콤보의 칸 순서인 배열을 트리의 수트로 옮긴다.
    fn in_tree(&self, values: &[f64]) -> Vec<f64> {
        let mut moved = zeros(values.len());
        for (&value, &slot) in values.iter().zip(&self.slots) {
            moved[slot] = value;
        }
        moved
    }

    /// 찬스 노드에서 보드에 없는 `card`를 깐다.
    fn deal(&mut self, card: Card, children: &'a [Node]) {
        let in_tree = self.suits.card(card);
        let index = unseen(self.suits.cards(self.cards))
            .position(|c| c == in_tree)
            .expect("보드에 없는 카드는 수트를 바꿔도 보드에 없다");
        let board: &'a Board = self.board;
        let deal = &board.deals()[index];
        self.node = &children[deal.computed];
        self.board = &board.runouts()[deal.computed];
        if let Some(mirror) = &deal.mirror {
            self.suits = mirror.suits.after(self.suits);
            for slot in &mut self.slots {
                *slot = mirror.slots[*slot];
            }
        }
        self.cards.insert(card);
    }

    /// 결정 노드의 `index`번째 행동을 따라간다.
    fn act(&mut self, index: usize, layout: &Layout) {
        let node = self.node;
        let Node::Decision(decision) = node else {
            unreachable!("행동은 결정 노드에서만 고른다");
        };
        let reach = match decision.player {
            Player::Oop => &mut self.oop_reach,
            Player::Ip => &mut self.ip_reach,
        };
        let width = reach.len();
        let mut frequencies = zeros(decision.actions.len() * width);
        decision.strategy_sum.frequencies(
            decision.actions.len(),
            layout.slots(decision.player),
            width,
            &mut frequencies,
        );
        let row = &frequencies[index * width..][..width];
        for (reach, &slot) in reach.iter_mut().zip(&self.slots) {
            *reach *= row[slot];
        }
        self.node = &decision.children[index];
    }
}

/// 결정 노드 하나의 결과. 콤보는 이 노드에서 행동하는 플레이어의 것이다.
#[derive(Clone, PartialEq, Debug)]
pub struct NodeStrategy {
    /// 이 노드에서 행동하는 플레이어.
    pub player: Player,
    pub actions: Vec<Action>,
    /// 레인지 전체의 액션 빈도. 콤보마다 이 노드에 올 확률(도달 확률과 맞붙을 수 있는 상대
    /// 콤보의 도달 확률을 곱한 값)로 가중한 평균이고 `actions`와 같은 순서다. 이 노드에 올 수
    /// 없으면 모두 0이다.
    pub average_frequencies: Vec<f32>,
    pub combos: Vec<ComboStrategy>,
}

/// 콤보 하나의 결과. 액션 빈도의 합은 1이다.
///
/// 상대 레인지의 모든 콤보와 카드가 겹쳐 실제로 나올 수 없는 콤보는 배울 값이 없어 균등 빈도로 남는다.
#[derive(Clone, PartialEq, Debug)]
pub struct ComboStrategy {
    pub combo: Combo,
    /// 시작 레인지의 가중치. 이 노드까지의 행동 빈도는 곱하지 않은 값이다.
    pub weight: f32,
    /// `weight`에 이 노드까지 이 플레이어가 그 행동들을 고른 빈도를 곱한 값.
    pub reach: f32,
    /// `NodeStrategy::actions`와 같은 순서다.
    pub frequencies: Vec<f32>,
    /// 이 노드부터 두 플레이어가 평균 전략을 쓸 때의 기대값(칩). 지금 폴드하면 0이고, 팟에서
    /// 가져올 것으로 기대하는 칩에서 앞으로 낼 칩을 뺀 값이다. 상대 콤보가 하나도 여기 올 수
    /// 없으면 `None`이다.
    pub ev: Option<f32>,
    /// 더 벳하지 않고 남은 카드를 깔아 쇼다운할 때의 승률(0~1, 무승부는 절반). `None`의 조건은
    /// `ev`와 같다.
    pub equity: Option<f32>,
}

impl NodeStrategy {
    /// 콤보가 레인지에 없거나 이 노드에 없는 액션이면 `None`.
    pub fn frequency(&self, combo: Combo, action: Action) -> Option<f32> {
        let index = self.actions.iter().position(|&a| a == action)?;
        let strategy = self.combos.iter().find(|s| s.combo == combo)?;
        Some(strategy.frequencies[index])
    }
}
