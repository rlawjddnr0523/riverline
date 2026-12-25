//! 스팟 풀이와 결과 조회.

use std::fmt;
use std::ops::ControlFlow;
use std::time::{Duration, Instant};

use rayon::{ThreadPool, ThreadPoolBuilder};

use crate::board::{Board, unseen};
use crate::card::{Card, CardSet};
use crate::class_values::{ClassValues, class_values};
use crate::combo::Combo;
use crate::dcfr::{self, Discount, Pass};
use crate::exploitability::{Play, exploitability, node_values, street_values};
use crate::memory;
use crate::spot::{Player, Spot, SpotConfig, SpotError};
use crate::symmetry::Suits;
use crate::tables::{self, View};
use crate::tree::{Action, Decision, Layout, Node, Street};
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
    solve_until(config, |event| {
        observe(event);
        ControlFlow::Continue(())
    })
}

/// [`solve_observed`]와 같고, `observe`가 [`ControlFlow::Break`]를 돌려주면 그때까지 마친 반복으로 답을
/// 만들고 끝낸다. 목표까지 풀지 않은 답이므로 [`Solution::exploitability`]로 정확도를 확인해야 한다.
/// [`Solution::resume`]으로 이어서 풀 수 있다.
///
/// 멈추기 전에 하던 반복을 마치고, 필요하면 exploitability를 한 번 더 계산한다.
pub fn solve_until(
    config: &SpotConfig,
    observe: impl FnMut(Progress<'_>) -> ControlFlow<()>,
) -> Result<Solution, SpotError> {
    let started = Instant::now();
    let spot = Spot::new(config)?;
    let layout = spot.layout();
    let runouts = spot.runouts(&layout);
    let board = Board::new(spot.board, &layout, &runouts);
    let street = spot.game_tree();
    let mut solution = Solution {
        tables: tables::zeroed(&street, &board),
        street,
        board,
        pool: thread_pool(spot.threads),
        layout,
        spot,
        exploitability: f64::INFINITY,
        iterations: 0,
        solve_time: Duration::ZERO,
        update_time: Duration::ZERO,
        peak_memory_bytes: None,
    };
    solution.iterate(started, observe);
    Ok(solution)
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
fn first_choice(root: View, layout: &Layout, spot: &Spot) -> FirstChoice {
    let mut node = &root.street.root;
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
    let width = layout.width(player);
    let frequencies = root.average_strategy(decision, width);
    let opponent_reach = spot.initial_reach(layout, player.opponent());
    let mut compatible = zeros(width);
    root.board
        .compatible_reach(player, &opponent_reach, &mut compatible);
    let mut pairs = zeros(width);
    product(&spot.initial_reach(layout, player), &compatible, &mut pairs);
    FirstChoice {
        player,
        actions: decision.actions.clone(),
        average_frequencies: weighted_frequencies(&frequencies, &pairs),
        combos: spot
            .range(player)
            .iter()
            .zip(layout.slots(player))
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
    /// 노드별 누적값과 보드별 콤보 목록이 쓰는 바이트 수. 프로그램 자체와 스레드마다의
    /// 임시 배열이 쓰는 수십 MB는 빠진다.
    pub memory_bytes: u64,
}

/// 스팟을 풀지 않고 게임 트리의 노드 수와 예상 메모리를 구한다. 트리를 만들지 않으므로 메모리에
/// 담을 수 없는 스팟에도 쓸 수 있다. 설정이 잘못됐으면 [`solve`]와 같은 오류를 낸다.
pub fn estimate(config: &SpotConfig) -> Result<TreeEstimate, SpotError> {
    let spot = Spot::new(config)?;
    let layout = spot.layout();
    let runouts = spot.runouts(&layout);
    let size = spot.game_tree().size(runouts.boards());
    let boards = Board::memory_bytes(spot.board, &layout, &runouts);
    Ok(TreeEstimate {
        nodes: size.nodes as u64,
        decision_nodes: size.decision_nodes as u64,
        memory_bytes: (size.table_len * size_of::<f32>()) as u64 + boards,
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
    /// 첫 스트리트.
    street: Street,
    /// 트리 전체의 누적값.
    tables: Vec<f32>,
    /// 루트의 보드.
    board: Board,
    /// 풀 때 쓴 스레드. 노드 조회도 여기서 순회한다.
    pool: ThreadPool,
    layout: Layout,
    spot: Spot,
    exploitability: f64,
    iterations: u32,
    solve_time: Duration,
    /// 반복에 쓴 시간의 합.
    update_time: Duration,
    peak_memory_bytes: Option<u64>,
}

impl Solution {
    /// 풀이를 멈춘 곳에서 이어서 푼다. 처음부터 한 번에 푼 것과 답이 같다.
    ///
    /// 목표와 최대 반복 횟수는 `config`에서 정한 것 대신 새로 받은 것을 쓴다. `max_iterations`는
    /// 처음부터 센 횟수다. 이미 목표에 닿았거나 그만큼 돌았으면 아무 일도 하지 않는다. `observe`는
    /// [`solve_until`]과 같다.
    ///
    /// # Panics
    ///
    /// `target_exploitability`가 0 이상의 수가 아니면 패닉한다.
    pub fn resume(
        &mut self,
        target_exploitability: f64,
        max_iterations: u32,
        observe: impl FnMut(Progress<'_>) -> ControlFlow<()>,
    ) {
        assert!(
            target_exploitability >= 0.0,
            "목표 exploitability는 0 이상이어야 합니다: {target_exploitability}"
        );
        self.spot.target_exploitability = target_exploitability;
        self.spot.max_iterations = max_iterations;
        if self.exploitability > target_exploitability && self.iterations < max_iterations {
            self.iterate(Instant::now(), observe);
        }
    }

    /// 목표나 최대 반복 횟수에 닿거나 `observe`가 멈추라고 할 때까지 반복한다. 적어도 한 번은 돈다.
    fn iterate(
        &mut self,
        started: Instant,
        mut observe: impl FnMut(Progress<'_>) -> ControlFlow<()>,
    ) {
        let [oop, ip] =
            [Player::Oop, Player::Ip].map(|player| self.spot.initial_reach(&self.layout, player));
        let mut values = [Player::Oop, Player::Ip].map(|player| zeros(self.layout.width(player)));
        loop {
            self.iterations += 1;
            let iterations = self.iterations;
            let discount = Discount::at(iterations);
            let update_started = Instant::now();
            let (street, board, tables) = (&self.street, &self.board, &mut self.tables);
            self.pool.install(|| {
                for (hero, own, opponent) in [(Player::Oop, &oop, &ip), (Player::Ip, &ip, &oop)] {
                    let pass = Pass { hero, discount };
                    let values = &mut values[hero.index()];
                    dcfr::update(street, board, pass, tables, own, opponent, values);
                }
            });

            self.update_time += update_started.elapsed();
            let stopped = observe(Progress::Iterated { iterations }).is_break();

            let is_last = stopped || iterations >= self.spot.max_iterations;
            if is_last || iterations.is_multiple_of(CHECK_INTERVAL) {
                let root = self.root_view();
                self.exploitability = self.pool.install(|| exploitability(root, &oop, &ip));
                let stopped = observe(Progress::Checked {
                    iterations,
                    exploitability: self.exploitability,
                    first_choice: &first_choice(self.root_view(), &self.layout, &self.spot),
                });
                if is_last
                    || stopped.is_break()
                    || self.exploitability <= self.spot.target_exploitability
                {
                    break;
                }
            }
        }
        self.solve_time += started.elapsed();
        self.peak_memory_bytes = memory::peak_memory_bytes();
    }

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
        self.update_time / self.iterations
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
            at.act(index);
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
        let (at, decision) = self.locate(path)?;
        Ok(self.strategy(decision, &at))
    }

    /// [`Solution::node_at`]의 결과와 행동마다의 EV.
    pub fn details_at(&self, path: &str) -> Result<NodeDetails, PathError> {
        let (at, decision) = self.locate(path)?;
        Ok(NodeDetails {
            strategy: self.strategy(decision, &at),
            action_evs: self.action_evs(decision, &at),
        })
    }

    /// 푼 스팟의 설정. 보드는 카드 번호 순이다.
    pub(crate) fn config(&self) -> SpotConfig {
        self.spot.config()
    }

    /// 루트의 스트리트.
    pub(crate) fn street(&self) -> &Street {
        &self.street
    }

    fn locate(&self, path: &str) -> Result<(Location<'_>, &Decision), PathError> {
        let steps = path.split('/').filter(|_| !path.is_empty());
        let mut at = self.start();
        let mut step = 0;
        for found in steps {
            step += 1;
            match at.node {
                Node::Chance(index) => {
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
                    at.deal(card, *index);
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
                    at.act(index);
                }
            }
        }
        match at.node {
            Node::Decision(decision) => Ok((at, decision)),
            // 올인 뒤에는 카드만 깔리므로 카드를 더 적어도 결정 노드가 없다.
            Node::Chance(_) if !at.street.street.has_decision(at.node) => {
                Err(PathError::HandOver { step })
            }
            Node::Chance(_) => Err(PathError::AwaitingCard {
                step,
                street: street_after(at.cards),
            }),
            Node::Terminal(_) => Err(PathError::HandOver { step }),
        }
    }

    /// 루트에서 두 플레이어가 평균 전략을 쓸 때, 핸드 클래스 쌍마다의 `player`의 값. 시작 레인지의
    /// 가중치는 전략을 푸는 데만 쓰이고 이 평균에는 들어가지 않는다.
    ///
    /// 모든 콤보가 든 플랍에서 반복 열 번쯤의 시간이 걸린다.
    pub fn class_values(&self, player: Player) -> ClassValues {
        let spot = &self.spot;
        self.pool.install(|| {
            class_values(
                self.root_view(),
                &self.layout,
                spot.board,
                player,
                spot.starting_pot,
                spot.stack * spot.starting_pot,
            )
        })
    }

    /// 루트에서 `player`의 콤보마다의 기대값과, 상대의 평균 전략을 가장 잘 공략할 때의 기대값.
    /// 레인지에 적은 순서이고 보드와 겹치는 콤보는 없다.
    ///
    /// exploitability는 가중치가 작은 콤보의 손해를 거의 반영하지 않는다. 그런 콤보의 전략이
    /// 충분히 수렴했는지는 여기서 두 값의 차이로 본다.
    pub fn root_evs(&self, player: Player) -> Vec<RootEv> {
        let root = self.root_view();
        let width = self.layout.width(player);
        let opponent_reach = self.spot.initial_reach(&self.layout, player.opponent());
        let mut compatible = zeros(width);
        root.board
            .compatible_reach(player, &opponent_reach, &mut compatible);
        let [average, best] = [Play::Average, Play::BestResponse].map(|play| {
            let mut values = zeros(width);
            self.pool
                .install(|| street_values(root, player, play, &opponent_reach, &mut values));
            values
        });
        let range = self.spot.range(player).iter();
        range
            .zip(self.layout.slots(player))
            .map(|(&(combo, weight), &slot)| {
                let against = compatible[slot];
                let ev = |values: &[f64]| {
                    (against > 0.0).then(|| (values[slot] / against + 0.5) * self.spot.starting_pot)
                };
                RootEv {
                    combo,
                    weight,
                    opponent_reach: against,
                    ev: ev(&average),
                    best_response_ev: ev(&best),
                }
            })
            .collect()
    }

    fn root_view(&self) -> View<'_> {
        View {
            street: &self.street,
            board: &self.board,
            tables: &self.tables,
        }
    }

    fn start(&self) -> Location<'_> {
        let players = [Player::Oop, Player::Ip];
        Location {
            street: self.root_view(),
            node: &self.street.root,
            cards: self.spot.board,
            suits: Suits::UNCHANGED,
            slots: players.map(|player| (0..self.layout.width(player)).collect()),
            reach: players.map(|player| self.spot.initial_reach(&self.layout, player)),
        }
    }

    /// `at`은 `decision`이 있는 지점이다. 보드와 겹치는 콤보는 결과에서 뺀다.
    ///
    /// 값 배열은 모두 트리의 수트로 계산하고, 콤보의 결과를 꺼낼 때만 `at.slots`로 바꾼다.
    fn strategy(&self, decision: &Decision, at: &Location) -> NodeStrategy {
        let player = decision.player;
        let reach = at.reach_in_tree(player);
        let opponent_reach = at.reach_in_tree(player.opponent());
        let width = self.layout.width(player);
        let frequencies = at.street.average_strategy(decision, width);

        let mut compatible = zeros(width);
        at.street
            .board
            .compatible_reach(player, &opponent_reach, &mut compatible);
        let mut values = zeros(width);
        let (street, node) = (at.street, at.node);
        self.pool.install(|| {
            let play = Play::Average;
            node_values(street, node, player, play, &opponent_reach, &mut values);
        });
        let mut showdown = zeros(width);
        at.street
            .board
            .showdown_over_runouts(player, &opponent_reach, &mut showdown);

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
                let i = at.slots[player.index()][slot];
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

    /// `decision`에서 행동마다의 EV. [`NodeDetails::action_evs`]다.
    fn action_evs(&self, decision: &Decision, at: &Location) -> Vec<Vec<Option<f32>>> {
        let player = decision.player;
        let opponent_reach = at.reach_in_tree(player.opponent());
        let width = self.layout.width(player);
        let board = at.street.board;
        let mut compatible = zeros(width);
        board.compatible_reach(player, &opponent_reach, &mut compatible);
        let street = at.street;
        let values: Vec<Vec<f64>> = decision
            .children
            .iter()
            .map(|child| {
                let mut values = zeros(width);
                self.pool.install(|| {
                    let play = Play::Average;
                    node_values(street, child, player, play, &opponent_reach, &mut values);
                });
                values
            })
            .collect();
        let range = self.spot.range(player).iter();
        range
            .zip(self.layout.slots(player))
            .filter(|((combo, _), _)| !combo.overlaps(at.cards))
            .map(|(_, &slot)| {
                let i = at.slots[player.index()][slot];
                let ev = |values: &Vec<f64>| {
                    // `strategy`의 EV와 같은 기준이다.
                    (compatible[i] > 0.0).then(|| {
                        let value = values[i] / compatible[i] + 0.5 + decision.invested;
                        (value * self.spot.starting_pot) as f32
                    })
                };
                values.iter().map(ev).collect()
            })
            .collect()
    }
}

/// 결정 노드 하나의 결과와 행동마다의 EV.
#[derive(Clone, PartialEq, Debug)]
pub struct NodeDetails {
    pub strategy: NodeStrategy,
    /// `strategy.combos`의 순서로, 콤보마다 `strategy.actions`의 순서로. 이 노드에서 그 행동을 하고
    /// 그 뒤로는 두 플레이어가 평균 전략을 쓸 때의 EV(칩)다. 기준과 `None`의 조건은
    /// [`ComboStrategy::ev`]와 같다.
    pub action_evs: Vec<Vec<Option<f32>>>,
}

/// 루트에서 액션 경로를 따라 도착한 지점.
struct Location<'a> {
    /// `node`가 있는 스트리트.
    street: View<'a>,
    node: &'a Node,
    /// 여기까지 깔린 카드.
    cards: CardSet,
    /// 트리에는 대표 카드만 있다. 실제로 깔린 카드의 수트를 이 순열로 바꾸면 `node`와 `board`를
    /// 만든 카드가 된다.
    suits: Suits,
    /// 플레이어마다, 값 배열의 칸마다, 그 콤보의 수트를 `suits`로 바꾼 콤보의 칸.
    slots: [Vec<usize>; 2],
    /// 플레이어마다, 시작 가중치에 여기까지의 평균 전략 빈도를 곱한 값.
    reach: [Vec<f64>; 2],
}

impl Location<'_> {
    /// `player`의 도달 확률을 트리의 수트로 옮긴 것.
    fn reach_in_tree(&self, player: Player) -> Vec<f64> {
        let reach = &self.reach[player.index()];
        let mut moved = zeros(reach.len());
        for (&value, &slot) in reach.iter().zip(&self.slots[player.index()]) {
            moved[slot] = value;
        }
        moved
    }

    /// 이 스트리트의 `chance`번째 찬스 노드에서 보드에 없는 `card`를 깐다.
    fn deal(&mut self, card: Card, chance: usize) {
        let in_tree = self.suits.card(card);
        let index = unseen(self.suits.cards(self.cards))
            .position(|c| c == in_tree)
            .expect("보드에 없는 카드는 수트를 바꿔도 보드에 없다");
        let deal = &self.street.board.deals()[index];
        self.street = self.street.runouts(chance)[deal.computed];
        self.node = &self.street.street.root;
        if let Some(mirror) = &deal.mirror {
            self.suits = mirror.suits.after(self.suits);
            for (player, slots) in [Player::Oop, Player::Ip].into_iter().zip(&mut self.slots) {
                for slot in slots {
                    *slot = mirror.slots(player)[*slot];
                }
            }
        }
        self.cards.insert(card);
    }

    /// 결정 노드의 `index`번째 행동을 따라간다.
    fn act(&mut self, index: usize) {
        let node = self.node;
        let Node::Decision(decision) = node else {
            unreachable!("행동은 결정 노드에서만 고른다");
        };
        let player = decision.player.index();
        let reach = &mut self.reach[player];
        let width = reach.len();
        let frequencies = self.street.average_strategy(decision, width);
        let row = &frequencies[index * width..][..width];
        for (reach, &slot) in reach.iter_mut().zip(&self.slots[player]) {
            *reach *= row[slot];
        }
        self.node = &decision.children[index];
    }
}

/// 루트에서 본 콤보 하나의 기대값(칩). 기준은 [`ComboStrategy::ev`]와 같다.
#[derive(Clone, PartialEq, Debug)]
pub struct RootEv {
    pub combo: Combo,
    /// 시작 레인지의 가중치.
    pub weight: f32,
    /// 이 콤보와 카드가 겹치지 않는 상대 콤보의 가중치 합. 콤보들의 평균을 낼 때 `weight`와 함께
    /// 곱한다.
    pub opponent_reach: f64,
    /// 두 플레이어가 평균 전략을 쓸 때. 맞붙을 상대 콤보가 없으면 `None`이다.
    pub ev: Option<f64>,
    /// 상대는 평균 전략을 쓰고 이 콤보만 언제나 가장 좋은 행동을 고를 때. `None`의 조건은 `ev`와
    /// 같다.
    pub best_response_ev: Option<f64>,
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
