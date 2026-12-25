//! 두세 명이 앉은 테이블의 프리플랍 게임.
//!
//! [`PreflopGame`](crate::PreflopGame)의 규칙을 세 명까지 넓힌 것이다. 허용하는 행동과 크기는 같은
//! [`PreflopActions`]로 정한다. 레이즈와 콜은 어느 자리나 할 수 있고, 림프는 SB만 한다. 플랍 이후의
//! 가치는 승률로 어림한다.
//!
//! # 두 명일 때와 다른 점
//!
//! - 플랍 이후에 먼저 행동하는 자리가 다르다. 둘이 앉으면 SB가 버튼이라 마지막에 행동하지만, 셋부터는
//!   SB가 맨 먼저 행동한다. 그래서 버튼이 폴드한 뒤의 SB와 BB는, 둘이 앉은 테이블과 플랍 이후의 유리한
//!   쪽이 반대다. 플랍을 보지 않는 올인·폴드 게임에서만 둘이 같다.
//! - 세 명부터는 한 명이 번 만큼 다른 한 명이 잃는 게임이 아니라서, 계산이 멈춘 곳이 하나뿐인 답이라는
//!   보장이 없다. 답에 얼마나 가까운지는 한 자리만 전략을 바꿔 더 벌 수 있는 양으로 잰다.
//! - 두 명만 남고 한 명이 폴드했으면, 승률은 폴드한 사람의 카드를 모르는 채로 구한 값을 쓴다. 폴드한
//!   사람이 무엇을 들었을지는 남은 사람들이 어떤 패를 들었을지에만 반영한다.

use std::array;
use std::collections::VecDeque;
use std::fmt;
use std::iter;
use std::time::{Duration, Instant};

use rayon::prelude::*;

use crate::all_in::all_in_matchup;
use crate::dcfr::Discount;
use crate::hand_class::HandClass;
use crate::preflop::{
    DecisionValues, Matrix, PerClass, PreflopAction, PreflopActions, PreflopError, PreflopGame,
    PreflopStrategy, RaiseResponse, Totals, add, product, proportions, sum, weigh,
};
use crate::push_fold::{BIG_BLIND, CHECK_INTERVAL, SMALL_BLIND};
use crate::three_way::ThreeWayEquities;

const CLASSES: usize = HandClass::COUNT;
/// 자기 콤보 하나마다 상대가 들 수 있는 콤보의 수.
const RIVAL_COMBOS: f64 = 1225.0;
/// 자기와 상대 한 명의 콤보가 정해졌을 때 다른 상대가 들 수 있는 콤보의 수.
const SECOND_RIVAL_COMBOS: f64 = 1128.0;

/// 테이블의 자리.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Seat {
    Btn,
    Sb,
    Bb,
}

/// `btn`, `sb`, `bb`.
impl fmt::Display for Seat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Seat::Btn => "btn",
            Seat::Sb => "sb",
            Seat::Bb => "bb",
        })
    }
}

/// 결정 노드 하나.
#[derive(Clone, PartialEq, Debug)]
pub struct TableDecision {
    /// 액션 경로. 첫 결정은 빈 문자열이다. 예: `raise2bb/fold`.
    pub path: String,
    pub seat: Seat,
    /// 할 수 있는 행동. 전략과 EV도 이 순서다.
    pub actions: Vec<PreflopAction>,
    /// 자리마다 지금까지 낸 칩(bb). 순서는 [`TableGame::seats`]다.
    pub put: Vec<f64>,
}

/// 프리플랍이 끝나는 곳 하나.
#[derive(Clone, PartialEq, Debug)]
pub struct TableEnd {
    pub path: String,
    /// 자리마다 낸 칩(bb). 순서는 [`TableGame::seats`]다.
    pub put: Vec<f64>,
    /// 폴드하지 않은 자리. 하나뿐이면 그 자리가 팟을 가져간다.
    pub left: Vec<Seat>,
    /// 올인해서 더 할 행동이 없는지. 아니면 `left`가 플랍을 본다.
    pub all_in: bool,
}

/// 자리마다의 번호. 프리플랍에서 행동하는 순서다.
type Index = usize;

#[derive(Clone, Copy)]
enum Next {
    Decision(usize),
    End(usize),
}

/// 두세 명이 앉은 프리플랍 게임.
pub struct TableGame {
    seats: &'static [Seat],
    /// 부모가 자식보다 앞에 온다. 0번이 첫 결정이다.
    decisions: Vec<TableDecision>,
    next: Vec<Vec<Next>>,
    ends: Vec<TableEnd>,
    shares: Shares,
}

/// 두 상대가 같은 카드를 드는, 있을 수 없는 경우를 어떻게 할지.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RivalOverlap {
    /// 빼고 센다. 세 자리의 손익을 더하면 0이다.
    Excluded,
    /// 그대로 둔다. 자기와 상대 한 명씩의 겹침만 따진다. 자리가 많아도 쓸 수 있는 어림이고, 폴드한 사람의
    /// 카드는 남은 사람들의 패에 영향을 주지 않는다.
    Ignored,
}

/// 셋이 앉은 게임에서 어림하는 것들.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct ThreeSeatModel {
    /// 둘이 플랍을 볼 때, 먼저 행동하는 자리의 승률에 곱하는 수.
    pub oop_factor: f64,
    /// 셋이 플랍을 볼 때, 맨 나중에 행동하는 자리가 아니면 승률에 곱하는 수.
    pub three_way_factor: f64,
    pub overlap: RivalOverlap,
}

impl Default for ThreeSeatModel {
    fn default() -> ThreeSeatModel {
        ThreeSeatModel {
            oop_factor: PreflopGame::DEFAULT_OOP_FACTOR,
            three_way_factor: PreflopGame::DEFAULT_OOP_FACTOR,
            overlap: RivalOverlap::Excluded,
        }
    }
}

/// 자기 클래스와 두 상대의 클래스마다 값 하나. 자기, 앞자리 상대, 뒷자리 상대 순이다.
type Cube = Vec<[[f32; CLASSES]; CLASSES]>;

/// 상대의 패가 나올 확률과 팟에서 자기가 얻는 몫. 행렬은 모두 상대의 클래스, 자기 클래스 순이다.
struct Shares {
    /// 자기 클래스가 정해졌을 때 상대가 그 클래스를 들 확률.
    deals: Matrix,
    /// 둘이 남았을 때의 몫. 올인했을 때와, 플랍에서 먼저 행동할 때와 나중에 행동할 때다.
    all_in: Matrix,
    flop: [Matrix; 2],
    three: Option<ThreeWayShares>,
}

struct ThreeWayShares {
    /// 자기 클래스가 정해졌을 때 두 상대가 그 클래스들을 들 확률. 두 상대를 바꿔도 같다.
    deals: Cube,
    /// 셋이 남았을 때의 몫에 `deals`를 곱한 것.
    all_in: Cube,
    /// 자기 자리마다 하나씩이다.
    flop: Vec<Cube>,
}

/// 풀이를 언제 멈출지.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct TableSolveConfig {
    /// 어느 자리든 혼자 전략을 바꿔 한 판에 평균 이만큼(bb)보다 더 벌 수 없으면 멈춘다.
    pub target_gain_bb: f64,
    pub max_iterations: u32,
}

impl Default for TableSolveConfig {
    fn default() -> TableSolveConfig {
        TableSolveConfig {
            target_gain_bb: 0.001,
            max_iterations: 5_000,
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct TableSolution {
    /// 순서는 [`TableGame::decisions`]다.
    pub strategy: PreflopStrategy,
    pub values: TableValues,
    pub iterations: u32,
    pub solve_time: Duration,
}

/// 전략을 평가한 결과. 손익은 모두 핸드를 시작할 때의 칩을 0으로 둔 것(bb)이다.
#[derive(Clone, PartialEq, Debug)]
pub struct TableValues {
    /// 자리마다의 평균 손익. 순서는 [`TableGame::seats`]다.
    pub average_evs: Vec<f64>,
    /// 자리마다, 그 자리만 전략을 바꿔 더 벌 수 있는 양.
    pub deviation_gains: Vec<f64>,
    /// 순서는 [`TableGame::decisions`]다.
    pub decisions: Vec<DecisionValues>,
    /// 핸드 하나가 거기서 끝날 확률. 순서는 [`TableGame::ends`]다.
    pub end_reaches: Vec<f64>,
}

impl TableGame {
    /// 둘이 앉은 게임. 플랍 이후를 [`PreflopGame::equity_flop_values`]로 어림한
    /// [`PreflopGame`]과 같다.
    ///
    /// [`PreflopGame`]: crate::PreflopGame
    /// [`PreflopGame::equity_flop_values`]: crate::PreflopGame::equity_flop_values
    pub fn two(
        starting_stack: f64,
        actions: &PreflopActions,
        oop_factor: f64,
    ) -> Result<TableGame, PreflopError> {
        TableGame::new(
            &[Seat::Sb, Seat::Bb],
            starting_stack,
            actions,
            oop_factor,
            None,
        )
    }

    /// 셋이 앉은 게임. 플랍 이후는 자리마다의 승률에 `model`의 수를 곱한 비율로 팟을 나눠 어림한다.
    pub fn three(
        starting_stack: f64,
        actions: &PreflopActions,
        model: &ThreeSeatModel,
        equities: &ThreeWayEquities,
    ) -> Result<TableGame, PreflopError> {
        let seats = &[Seat::Btn, Seat::Sb, Seat::Bb];
        let three = Some((equities, model));
        TableGame::new(seats, starting_stack, actions, model.oop_factor, three)
    }

    fn new(
        seats: &'static [Seat],
        starting_stack: f64,
        actions: &PreflopActions,
        oop_factor: f64,
        three: Option<(&ThreeWayEquities, &ThreeSeatModel)>,
    ) -> Result<TableGame, PreflopError> {
        actions.check(starting_stack)?;
        for factor in iter::once(oop_factor).chain(three.map(|(_, model)| model.three_way_factor)) {
            if !(factor.is_finite() && factor > 0.0) {
                return Err(PreflopError::InvalidOopFactor(factor));
            }
        }
        let mut game = TableGame {
            seats,
            decisions: Vec::new(),
            next: Vec::new(),
            ends: Vec::new(),
            shares: Shares::new(seats, oop_factor, three),
        };
        game.grow(Hand::deal(seats), starting_stack, actions);
        Ok(game)
    }

    /// 자리의 순서. 프리플랍에서 행동하는 순서다.
    pub fn seats(&self) -> &'static [Seat] {
        self.seats
    }

    /// 결정 노드 전체. 앞의 결정이 뒤의 결정보다 먼저 온다.
    pub fn decisions(&self) -> &[TableDecision] {
        &self.decisions
    }

    pub fn ends(&self) -> &[TableEnd] {
        &self.ends
    }

    fn index(&self, seat: Seat) -> Index {
        self.seats
            .iter()
            .position(|&other| other == seat)
            .expect("앉은 자리다")
    }

    /// `hand`에서 이어지는 트리를 붙인다.
    fn grow(&mut self, hand: Hand, stack: f64, actions: &PreflopActions) -> Next {
        let left: Vec<Seat> = hand.left().map(|index| self.seats[index]).collect();
        let Some(&index) = hand.waiting.front().filter(|_| left.len() > 1) else {
            self.ends.push(TableEnd {
                path: hand.path,
                put: hand.put,
                left,
                all_in: hand.stage == Stage::AllIn,
            });
            return Next::End(self.ends.len() - 1);
        };
        let seat = self.seats[index];
        let options = hand.stage.options(seat, stack, actions);
        let decision = self.decisions.len();
        self.decisions.push(TableDecision {
            path: hand.path.clone(),
            seat,
            actions: options.clone(),
            put: hand.put.clone(),
        });
        self.next.push(Vec::new());
        for action in options {
            let next = self.grow(hand.after(action, stack), stack, actions);
            self.next[decision].push(next);
        }
        Next::Decision(decision)
    }
}

/// 진행 중인 핸드.
#[derive(Clone)]
struct Hand {
    path: String,
    put: Vec<f64>,
    folded: Vec<bool>,
    /// 아직 답해야 하는 자리. 앞에서부터 행동한다.
    waiting: VecDeque<Index>,
    stage: Stage,
}

/// 지금까지의 가장 큰 벳이 무엇인지.
#[derive(Clone, Copy, PartialEq)]
enum Stage {
    Blinds,
    Limped,
    Opened,
    LimpRaised,
    ThreeBet,
    AllIn,
}

impl Stage {
    fn options(self, seat: Seat, stack: f64, actions: &PreflopActions) -> Vec<PreflopAction> {
        use PreflopAction::{AllIn, Call, Check, Fold, Limp, RaiseTo};

        let raise = |size: Option<f64>| size.filter(|&size| size < stack).map(RaiseTo);
        let respond = |response: RaiseResponse, reraise: Option<PreflopAction>| {
            iter::once(Fold)
                .chain(response.call.then_some(Call))
                .chain(reraise)
                .chain(response.all_in.then_some(AllIn))
                .collect()
        };
        match self {
            Stage::Blinds => {
                let limp = seat == Seat::Sb && actions.limp && BIG_BLIND < stack;
                iter::once(Fold)
                    .chain(limp.then_some(Limp))
                    .chain(raise(actions.open_raise))
                    .chain(actions.open_all_in.then_some(AllIn))
                    .collect()
            }
            Stage::Limped => iter::once(Check)
                .chain(raise(actions.limp_raise))
                .chain(actions.limp_all_in.then_some(AllIn))
                .collect(),
            Stage::Opened => respond(actions.versus_open_raise, raise(actions.three_bet)),
            Stage::LimpRaised => respond(actions.versus_limp_raise, None),
            Stage::ThreeBet => respond(actions.versus_three_bet, None),
            Stage::AllIn => vec![Fold, Call],
        }
    }
}

impl Hand {
    /// 블라인드만 낸 상태.
    fn deal(seats: &[Seat]) -> Hand {
        Hand {
            path: String::new(),
            put: seats
                .iter()
                .map(|seat| match seat {
                    Seat::Btn => 0.0,
                    Seat::Sb => SMALL_BLIND,
                    Seat::Bb => BIG_BLIND,
                })
                .collect(),
            folded: vec![false; seats.len()],
            waiting: (0..seats.len()).collect(),
            stage: Stage::Blinds,
        }
    }

    fn left(&self) -> impl Iterator<Item = Index> {
        (0..self.put.len()).filter(|&index| !self.folded[index])
    }

    fn after(&self, action: PreflopAction, stack: f64) -> Hand {
        let mut hand = self.clone();
        let index = hand.waiting.pop_front().expect("행동할 자리가 있다");
        hand.path = if self.path.is_empty() {
            action.to_string()
        } else {
            format!("{}/{action}", self.path)
        };
        match action {
            PreflopAction::Fold => hand.folded[index] = true,
            PreflopAction::Check => {}
            PreflopAction::Limp => {
                hand.put[index] = BIG_BLIND;
                hand.stage = Stage::Limped;
            }
            PreflopAction::Call => hand.put[index] = self.put.iter().copied().fold(0.0, f64::max),
            PreflopAction::RaiseTo(size) => {
                let stage = match self.stage {
                    Stage::Blinds => Stage::Opened,
                    Stage::Limped => Stage::LimpRaised,
                    _ => Stage::ThreeBet,
                };
                hand.raise(index, size, stage);
            }
            PreflopAction::AllIn => hand.raise(index, stack, Stage::AllIn),
        }
        hand
    }

    /// 올리면 폴드하지 않은 나머지가 다음 자리부터 다시 답한다.
    fn raise(&mut self, index: Index, to: f64, stage: Stage) {
        let count = self.put.len();
        self.put[index] = to;
        self.stage = stage;
        self.waiting = (1..count)
            .map(|step| (index + step) % count)
            .filter(|&other| !self.folded[other])
            .collect();
    }
}

/// 플랍부터 행동하는 순서. 작을수록 먼저다. 둘이 앉으면 SB가 버튼이다.
fn flop_order(seats: &[Seat], seat: Seat) -> usize {
    match seat {
        Seat::Sb if seats.len() == 2 => 2,
        Seat::Sb => 0,
        Seat::Bb => 1,
        Seat::Btn => 2,
    }
}

impl Shares {
    fn new(
        seats: &[Seat],
        oop_factor: f64,
        three: Option<(&ThreeWayEquities, &ThreeSeatModel)>,
    ) -> Shares {
        let matrix = |value: &dyn Fn(HandClass, HandClass) -> f64| -> Matrix {
            let row = |rival| {
                let mut row = [0.0; CLASSES];
                for own in HandClass::all() {
                    row[own.index()] = value(own, rival);
                }
                row
            };
            HandClass::all().map(row).collect()
        };
        let share = |split: &dyn Fn(f64) -> f64| {
            matrix(&|own, rival| split(all_in_matchup(own, rival).equity()))
        };
        let deals = matrix(&|own, rival| {
            let pairs = f64::from(all_in_matchup(own, rival).combo_pairs);
            pairs / (own.combo_count() as f64 * RIVAL_COMBOS)
        });
        Shares {
            all_in: share(&|equity| equity),
            flop: [
                share(&|equity| oop_factor * equity / (oop_factor * equity + 1.0 - equity)),
                share(&|equity| equity / (equity + oop_factor * (1.0 - equity))),
            ],
            three: three.map(|(equities, model)| {
                let deals = match model.overlap {
                    RivalOverlap::Excluded => dealt_apart(),
                    RivalOverlap::Ignored => cube(|own, first, second| {
                        deals[first.index()][own.index()] * deals[second.index()][own.index()]
                    }),
                };
                ThreeWayShares::new(seats, model.three_way_factor, equities, deals)
            }),
            deals,
        }
    }
}

fn cube(value: impl Fn(HandClass, HandClass, HandClass) -> f64 + Sync) -> Cube {
    let mut cube = vec![[[0.0; CLASSES]; CLASSES]; CLASSES];
    cube.par_iter_mut().enumerate().for_each(|(own, table)| {
        let own = HandClass::from_index(own).expect("169 미만이다");
        for (row, first) in table.iter_mut().zip(HandClass::all()) {
            for (cell, second) in row.iter_mut().zip(HandClass::all()) {
                *cell = value(own, first, second) as f32;
            }
        }
    });
    cube
}

/// 자기 클래스가 정해졌을 때, 카드가 겹치지 않는 두 상대가 그 클래스들을 들 확률.
fn dealt_apart() -> Cube {
    let combos: Vec<(u64, usize)> = HandClass::all()
        .flat_map(|class| class.combos().map(move |combo| (combo, class.index())))
        .map(|(combo, class)| {
            let bits = combo
                .cards()
                .iter()
                .fold(0, |bits, card| bits | 1 << card.index());
            (bits, class)
        })
        .collect();
    let mut cube = vec![[[0.0; CLASSES]; CLASSES]; CLASSES];
    cube.par_iter_mut().enumerate().for_each(|(own, table)| {
        // 무늬를 바꿔도 같으므로 자기 클래스의 콤보는 하나만 본다.
        let &(mine, _) = combos
            .iter()
            .find(|&&(_, class)| class == own)
            .expect("클래스마다 콤보가 있다");
        let mut counts = vec![[0u32; CLASSES]; CLASSES];
        for &(first, a) in combos.iter().filter(|&&(cards, _)| cards & mine == 0) {
            for &(second, b) in &combos {
                counts[a][b] += u32::from(second & (mine | first) == 0);
            }
        }
        for (row, counts) in table.iter_mut().zip(&counts) {
            for (cell, &count) in row.iter_mut().zip(counts) {
                *cell = (f64::from(count) / (RIVAL_COMBOS * SECOND_RIVAL_COMBOS)) as f32;
            }
        }
    });
    cube
}

impl ThreeWayShares {
    fn new(
        seats: &[Seat],
        factor: f64,
        equities: &ThreeWayEquities,
        deals: Cube,
    ) -> ThreeWayShares {
        // 자리마다 승률에 곱하는 수로 팟을 나눈다.
        let table = |weights: [f64; 3]| -> Cube {
            cube(|own, first, second| {
                let parts = [
                    weights[0] * equities.matchup_sixths(own, first, second),
                    weights[1] * equities.matchup_sixths(first, own, second),
                    weights[2] * equities.matchup_sixths(second, own, first),
                ];
                let total: f64 = parts.iter().sum();
                // 있을 수 없는 셋이다. 겹침을 빼지 않으면 이런 셋에도 아주 작은 확률이 남는다.
                let share = if total > 0.0 {
                    parts[0] / total
                } else {
                    1.0 / 3.0
                };
                share * f64::from(deals[own.index()][first.index()][second.index()])
            })
        };
        let weight = |seat: Seat| match flop_order(seats, seat) {
            2 => 1.0,
            _ => factor,
        };
        ThreeWayShares {
            all_in: table([1.0; 3]),
            flop: (0..seats.len())
                .map(|own| {
                    let mut rivals = (0..seats.len()).filter(|&index| index != own);
                    let mut next = || weight(seats[rivals.next().expect("상대가 둘이다")]);
                    table([weight(seats[own]), next(), next()])
                })
                .collect(),
            deals,
        }
    }

    /// 자기 클래스마다, 두 상대의 패에 걸친 합. `row(자기, 앞자리 상대, 칸들)`이 `칸들`에 앞자리 상대의
    /// 클래스 하나가 보태는 값을 더하면, 뒷자리 상대의 `weights`로 모두 더한다.
    fn total(
        first: &PerClass,
        row: impl Fn(usize, usize, f32, &mut [f32; CLASSES]) + Sync,
        weights: impl Fn(usize, usize) -> f64 + Sync,
    ) -> PerClass {
        let mut out = [0.0; CLASSES];
        out.par_iter_mut().enumerate().for_each(|(own, out)| {
            let mut cells = [0.0; CLASSES];
            for (class, &reach) in first.iter().enumerate() {
                if reach > 0.0 {
                    row(own, class, reach as f32, &mut cells);
                }
            }
            *out = cells
                .iter()
                .enumerate()
                .map(|(class, &cell)| f64::from(cell) * weights(own, class))
                .sum();
        });
        out
    }

    /// `folded`와 `other`가 모두 여기까지 올 확률에 `value(자기, other의 클래스)`를 곱한 합.
    fn versus_one(
        &self,
        folded: &PerClass,
        other: &PerClass,
        value: impl Fn(usize, usize) -> f64 + Sync,
    ) -> PerClass {
        ThreeWayShares::total(
            folded,
            |own, class, reach, cells| {
                for (cell, deal) in cells.iter_mut().zip(&self.deals[own][class]) {
                    *cell += reach * deal;
                }
            },
            |own, class| other[class] * value(own, class),
        )
    }

    /// 셋이 모두 남았을 때의 손익.
    fn versus_two(
        &self,
        shares: &Cube,
        [first, second]: [&PerClass; 2],
        pot: f64,
        put: f64,
    ) -> PerClass {
        let (pot, put) = (pot as f32, put as f32);
        ThreeWayShares::total(
            first,
            |own, class, reach, cells| {
                let deals = &self.deals[own][class];
                for ((cell, share), deal) in cells.iter_mut().zip(&shares[own][class]).zip(deals) {
                    *cell += reach * (pot * share - put * deal);
                }
            },
            |_, class| second[class],
        )
    }
}

struct Worth {
    /// 모두 주어진 전략을 쓸 때.
    average: PerClass,
    /// 이 자리만 best response를 쓸 때.
    best: PerClass,
}

impl TableGame {
    /// 모든 자리의 전략을 DCFR로 함께 고친다. 목표에 닿았는지는 결과의
    /// [`deviation_gains`](TableValues::deviation_gains)로 확인한다.
    pub fn solve(&self, config: &TableSolveConfig) -> Result<TableSolution, PreflopError> {
        let empty = self.decisions.iter().map(|d| Totals::new(d.actions.len()));
        self.run(empty.collect(), config)
    }

    /// `start`의 전략에서 시작해 푼다. 세 명부터는 답이 하나라는 보장이 없으므로, 출발점을 바꿔도 같은 답이
    /// 나오는지 볼 때 쓴다.
    pub fn solve_from(
        &self,
        start: &PreflopStrategy,
        config: &TableSolveConfig,
    ) -> Result<TableSolution, PreflopError> {
        self.check_shape(start)?;
        let totals = start.frequencies.iter().map(|frequencies| Totals {
            regrets: frequencies.clone(),
            ..Totals::new(frequencies.len())
        });
        self.run(totals.collect(), config)
    }

    fn run(
        &self,
        mut totals: Vec<Totals>,
        config: &TableSolveConfig,
    ) -> Result<TableSolution, PreflopError> {
        let started = Instant::now();
        let target = config.target_gain_bb;
        if !(target.is_finite() && target >= 0.0) {
            return Err(PreflopError::InvalidTargetExploitability(target));
        }
        if config.max_iterations == 0 {
            return Err(PreflopError::ZeroMaxIterations);
        }
        let start = vec![[1.0; CLASSES]; self.seats.len()];
        let mut iterations = 0;
        loop {
            iterations += 1;
            let discount = Discount::at(iterations);
            for hero in 0..self.seats.len() {
                self.update(Next::Decision(0), hero, discount, &mut totals, &start);
            }
            let is_last = iterations == config.max_iterations;
            if is_last || iterations % CHECK_INTERVAL == 0 {
                let strategy = PreflopStrategy {
                    frequencies: totals.iter().map(|t| proportions(&t.strategy)).collect(),
                };
                let values = self.measure(&strategy);
                if is_last || values.deviation_gains.iter().all(|&gain| gain <= target) {
                    return Ok(TableSolution {
                        strategy,
                        values,
                        iterations,
                        solve_time: started.elapsed(),
                    });
                }
            }
        }
    }

    /// `hero`의 상대들. 자리 순이다.
    fn rivals(&self, hero: Index) -> impl Iterator<Item = Index> {
        (0..self.seats.len()).filter(move |&index| index != hero)
    }

    /// `hero`의 클래스마다, 나머지 자리가 모두 `reach`대로 여기까지 올 확률.
    fn arrive(&self, hero: Index, reach: &[PerClass]) -> PerClass {
        let mut rivals = self.rivals(hero).map(|index| &reach[index]);
        let first = rivals.next().expect("상대가 있다");
        match (&self.shares.three, rivals.next()) {
            (Some(three), Some(second)) => three.versus_one(first, second, |_, _| 1.0),
            _ => weigh(&self.shares.deals, first),
        }
    }

    /// `hero`가 폴드하지 않은 채 끝난 곳의 값. 상대들의 도달 확률로 가중한 손익이다.
    fn settle(&self, end: &TableEnd, hero: Index, reach: &[PerClass]) -> PerClass {
        let pot: f64 = end.put.iter().sum();
        let put = end.put[hero];
        let stays = |index: &Index| end.left.contains(&self.seats[*index]);
        let playing: Vec<Index> = self.rivals(hero).filter(stays).collect();
        let shares = &self.shares;
        let versus = |rival: Index| {
            let order = |index: Index| flop_order(self.seats, self.seats[index]);
            let shares = if end.all_in {
                &shares.all_in
            } else {
                &shares.flop[usize::from(order(hero) > order(rival))]
            };
            move |own: usize, class: usize| pot * shares[class][own] - put
        };
        match (&shares.three, &playing[..]) {
            (_, []) => self.arrive(hero, reach).map(|chance| (pot - put) * chance),
            (None, &[rival, ..]) => {
                let value = versus(rival);
                let mut out = [0.0; CLASSES];
                for (class, &chance) in reach[rival].iter().enumerate() {
                    for (own, out) in out.iter_mut().enumerate() {
                        *out += chance * shares.deals[class][own] * value(own, class);
                    }
                }
                out
            }
            (Some(three), &[rival]) => {
                let folded = self.rivals(hero).find(|&index| index != rival);
                let folded = folded.expect("상대가 둘이다");
                three.versus_one(&reach[folded], &reach[rival], versus(rival))
            }
            (Some(three), &[first, second, ..]) => {
                let shares = if end.all_in {
                    &three.all_in
                } else {
                    &three.flop[hero]
                };
                three.versus_two(shares, [&reach[first], &reach[second]], pot, put)
            }
        }
    }

    /// 결정 하나에서 행동마다 이어지는 곳의 값. 자기가 폴드하면 뒤는 보지 않아도 된다.
    fn follow<T>(
        &self,
        decision: usize,
        strategy: &[PerClass],
        hero: Index,
        reach: &[PerClass],
        mut fold: impl FnMut(PerClass) -> T,
        mut visit: impl FnMut(Next, &[PerClass]) -> T,
    ) -> Vec<T> {
        let TableDecision {
            seat, actions, put, ..
        } = &self.decisions[decision];
        let seat = self.index(*seat);
        actions
            .iter()
            .zip(&self.next[decision])
            .zip(strategy)
            .map(|((&action, &next), frequencies)| {
                if seat == hero && action == PreflopAction::Fold {
                    return fold(self.arrive(hero, reach).map(|chance| -put[hero] * chance));
                }
                let mut reach = reach.to_vec();
                reach[seat] = product(&reach[seat], frequencies);
                visit(next, &reach)
            })
            .collect()
    }

    /// 풀이와 상관없이, 주어진 전략을 평가한다. 결정과 행동의 수는 [`TableGame::decisions`]와 같아야 한다.
    pub fn evaluate(&self, strategy: &PreflopStrategy) -> Result<TableValues, PreflopError> {
        self.check_shape(strategy)?;
        Ok(self.measure(strategy))
    }

    fn check_shape(&self, strategy: &PreflopStrategy) -> Result<(), PreflopError> {
        let widths = self.decisions.iter().map(|d| d.actions.len());
        if widths.eq(strategy.frequencies.iter().map(Vec::len)) {
            Ok(())
        } else {
            Err(PreflopError::StrategyShapeMismatch)
        }
    }

    /// 한 번 순회하며 `hero`의 누적값을 갱신한다.
    fn update(
        &self,
        node: Next,
        hero: Index,
        discount: Discount,
        totals: &mut [Totals],
        reach: &[PerClass],
    ) -> PerClass {
        let index = match node {
            Next::Decision(index) => index,
            Next::End(end) => return self.settle(&self.ends[end], hero, reach),
        };
        let strategy = proportions(&totals[index].regrets);
        let action_values = self.follow(
            index,
            &strategy,
            hero,
            reach,
            |values| values,
            |next, reach| self.update(next, hero, discount, totals, reach),
        );
        let mut node_values = [0.0; CLASSES];
        if self.index(self.decisions[index].seat) != hero {
            for values in &action_values {
                add(&mut node_values, values);
            }
            return node_values;
        }
        for (values, frequencies) in action_values.iter().zip(&strategy) {
            add(&mut node_values, &product(values, frequencies));
        }
        let totals = &mut totals[index];
        for (action, values) in action_values.iter().enumerate() {
            for class in 0..CLASSES {
                let regret = &mut totals.regrets[action][class];
                let factor = discount.regret_factor(*regret);
                *regret = *regret * factor + values[class] - node_values[class];
                let sum = &mut totals.strategy[action][class];
                *sum = *sum * discount.strategy + reach[hero][class] * strategy[action][class];
            }
        }
        node_values
    }

    fn measure(&self, strategy: &PreflopStrategy) -> TableValues {
        let start = vec![[1.0; CLASSES]; self.seats.len()];
        let mut decisions = vec![None; self.decisions.len()];
        let worths: Vec<Worth> = (0..self.seats.len())
            .map(|hero| self.judge(Next::Decision(0), hero, strategy, &mut decisions, &start))
            .collect();
        let mean = |values: &PerClass| -> f64 {
            HandClass::all()
                .map(|class| dealt(class) * values[class.index()])
                .sum()
        };
        let mut end_reaches = vec![0.0; self.ends.len()];
        self.count_ends(Next::Decision(0), strategy, &start, &mut end_reaches);
        TableValues {
            average_evs: worths.iter().map(|worth| mean(&worth.average)).collect(),
            deviation_gains: worths
                .iter()
                .map(|worth| mean(&worth.best) - mean(&worth.average))
                .collect(),
            decisions: decisions
                .into_iter()
                .map(|values| values.expect("모든 결정에는 주인이 있다"))
                .collect(),
            end_reaches,
        }
    }

    /// 한 번 순회하며 `hero`의 결정들을 `report`에 채운다.
    fn judge(
        &self,
        node: Next,
        hero: Index,
        strategy: &PreflopStrategy,
        report: &mut [Option<DecisionValues>],
        reach: &[PerClass],
    ) -> Worth {
        let settled = |values| Worth {
            average: values,
            best: values,
        };
        let index = match node {
            Next::Decision(index) => index,
            Next::End(end) => return settled(self.settle(&self.ends[end], hero, reach)),
        };
        let frequencies = &strategy.frequencies[index];
        let worths = self.follow(index, frequencies, hero, reach, settled, |next, reach| {
            self.judge(next, hero, strategy, report, reach)
        });
        let mut worth = settled([0.0; CLASSES]);
        if self.index(self.decisions[index].seat) != hero {
            for child in &worths {
                add(&mut worth.average, &child.average);
                add(&mut worth.best, &child.best);
            }
            return worth;
        }
        worth.best = [f64::NEG_INFINITY; CLASSES];
        for (child, frequencies) in worths.iter().zip(frequencies) {
            add(&mut worth.average, &product(&child.average, frequencies));
            for (best, value) in worth.best.iter_mut().zip(&child.best) {
                *best = best.max(*value);
            }
        }
        let arrive = self.arrive(hero, reach);
        let class_reach: PerClass = array::from_fn(|class| {
            let hand_class = HandClass::from_index(class).expect("169 미만이다");
            dealt(hand_class) * reach[hero][class] * arrive[class]
        });
        let total = sum(&class_reach);
        report[index] = Some(DecisionValues {
            reach: total,
            class_reach,
            average_frequencies: frequencies
                .iter()
                .map(|frequencies| {
                    let taken = sum(&product(&class_reach, frequencies));
                    if total > 0.0 { taken / total } else { 0.0 }
                })
                .collect(),
            action_evs: worths
                .iter()
                .map(|child| {
                    array::from_fn(|class| {
                        (arrive[class] > 0.0).then(|| child.average[class] / arrive[class])
                    })
                })
                .collect(),
        });
        worth
    }

    /// 핸드가 어디서 끝나는지 센다. 남은 자리 가운데 맨 앞의 시점에서 본 확률이다.
    fn count_ends(
        &self,
        node: Next,
        strategy: &PreflopStrategy,
        reach: &[PerClass],
        out: &mut [f64],
    ) {
        match node {
            Next::End(end) => {
                let hero = self.index(self.ends[end].left[0]);
                let arrive = product(&self.arrive(hero, reach), &reach[hero]);
                out[end] = HandClass::all()
                    .map(|class| dealt(class) * arrive[class.index()])
                    .sum();
            }
            Next::Decision(index) => {
                let seat = self.index(self.decisions[index].seat);
                for (&next, frequencies) in
                    self.next[index].iter().zip(&strategy.frequencies[index])
                {
                    let mut reach = reach.to_vec();
                    reach[seat] = product(&reach[seat], frequencies);
                    self.count_ends(next, strategy, &reach, out);
                }
            }
        }
    }
}

/// 이 클래스를 받을 확률.
fn dealt(class: HandClass) -> f64 {
    class.combo_count() as f64 / 1326.0
}
