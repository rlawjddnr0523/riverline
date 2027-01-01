//! 2~9명이 앉은 테이블의 프리플랍 게임.
//!
//! [`PreflopGame`]의 규칙을 여러 명으로 넓힌 것이다. 허용하는 행동과 크기는 같은 [`PreflopActions`]로
//! 정한다. 레이즈와 콜은 어느 자리나 할 수 있고, 림프는 SB만 한다. 플랍은 세 명까지 보므로, 이미 셋이 같은
//! 칩을 냈으면 다음 사람은 폴드하거나 올인해야 한다. 플랍 이후의 가치는 승률로 어림한다.
//!
//! # 두 명일 때와 다른 점
//!
//! - 플랍 이후에 먼저 행동하는 자리가 다르다. 둘이 앉으면 SB가 버튼이라 마지막에 행동하지만, 셋부터는
//!   SB가 맨 먼저 행동한다. 그래서 앞사람이 모두 폴드한 뒤의 SB와 BB는, 둘이 앉은 테이블과 플랍 이후의
//!   유리한 쪽이 반대다. 플랍을 보지 않는 올인·폴드 게임에서만 둘이 같다.
//! - 세 명부터는 한 명이 번 만큼 다른 한 명이 잃는 게임이 아니라서, 계산이 멈춘 곳이 하나뿐인 답이라는
//!   보장이 없다. 답에 얼마나 가까운지는 한 자리만 전략을 바꿔 더 벌 수 있는 양으로 잰다.
//!
//! # 어림하는 것
//!
//! - 폴드한 사람이 있으면, 남은 사람의 승률은 폴드한 사람의 카드를 모르는 채로 구한 값을 쓴다. 폴드한
//!   사람이 무엇을 들었을지는 남은 사람들이 어떤 패를 들었을지에만 반영한다.
//! - 넷부터는 자기와 상대 한 명씩의 카드 겹침만 따진다([`RivalOverlap::Ignored`]).
//! - 올인한 판에는 세 명까지만 남는다. 이미 셋이 올인했으면 다음 사람은 폴드한다.

mod smoothed;
mod trial;

use std::array;
use std::collections::VecDeque;
use std::fmt;
use std::iter;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use rayon::prelude::*;

use crate::all_in::all_in_matchup;
use crate::dcfr::Discount;
use crate::hand_class::HandClass;
use crate::preflop::{
    DecisionValues, FlopValueTable, Matrix, PerClass, PreflopAction, PreflopActions, PreflopError,
    PreflopGame, PreflopStrategy, RaiseResponse, Totals, add, product, proportions, sum, weigh,
};
use crate::push_fold::{BIG_BLIND, CHECK_INTERVAL, SMALL_BLIND};
use crate::spot::Player;
use crate::three_way::ThreeWayEquities;

pub use smoothed::TableStart;
pub use trial::{Estimate, Leak, SeatTrial, TableTrialConfig};

const CLASSES: usize = HandClass::COUNT;
/// 자기 콤보 하나마다 상대가 들 수 있는 콤보의 수.
const RIVAL_COMBOS: f64 = 1225.0;
/// 자기와 상대 한 명의 콤보가 정해졌을 때 다른 상대가 들 수 있는 콤보의 수.
const SECOND_RIVAL_COMBOS: f64 = 1128.0;
/// 플랍을 보거나 올인한 판에 남을 수 있는 사람의 수.
const MAX_PLAYERS_LEFT: usize = 3;
/// 결정의 EV를 구할 때, 거기 이르렀다고 치고 상대들이 이보다 드물게 가는 가지는 보지 않는다.
const RARE_BELOW: f64 = 1e-2;

/// 테이블의 자리. 프리플랍에서 행동하는 순서다.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Seat {
    Utg,
    Utg1,
    Utg2,
    Lj,
    Hj,
    Co,
    Btn,
    Sb,
    Bb,
}

impl Seat {
    pub const ALL: [Seat; 9] = [
        Seat::Utg,
        Seat::Utg1,
        Seat::Utg2,
        Seat::Lj,
        Seat::Hj,
        Seat::Co,
        Seat::Btn,
        Seat::Sb,
        Seat::Bb,
    ];
}

/// `utg`, `utg1`, `utg2`, `lj`, `hj`, `co`, `btn`, `sb`, `bb`.
impl fmt::Display for Seat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Seat::Utg => "utg",
            Seat::Utg1 => "utg1",
            Seat::Utg2 => "utg2",
            Seat::Lj => "lj",
            Seat::Hj => "hj",
            Seat::Co => "co",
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
    /// 자리마다 낸 칩(bb). 순서는 [`TableGame::seats`]다. 앤티도 들어 있고, 올인을 아무도 다 받지 못해
    /// 돌려받은 칩은 빠져 있다.
    pub put: Vec<f64>,
    /// 폴드하지 않은 자리. 하나뿐이면 그 자리가 팟을 가져간다.
    pub left: Vec<Seat>,
    /// 올인해서 더 할 행동이 없는지. 아니면 `left`가 플랍을 본다.
    pub all_in: bool,
}

/// 둘이 플랍을 보는 곳 하나. 포스트플랍 스팟의 시작 팟, 유효 스택, 행동 순서를 알려 준다.
#[derive(Clone, PartialEq, Debug)]
pub struct TableFlop {
    /// [`TableGame::ends`]의 번호.
    pub end: usize,
    pub path: String,
    /// 플랍을 시작할 때의 팟(bb). 폴드한 사람이 낸 칩도 들어 있다.
    pub pot: f64,
    /// 플랍을 시작할 때 남은 스택(bb).
    pub effective_stack: f64,
    /// 플랍부터 나중에 행동하는 자리.
    pub ip: Seat,
    /// 플랍부터 먼저 행동하는 자리.
    pub oop: Seat,
    /// 프리플랍에서 마지막으로 레이즈한 사람이 IP인지 OOP인지. 아무도 하지 않았으면 `None`이다.
    pub aggressor: Option<Player>,
}

/// 전략을 쓸 때 둘이 플랍 하나에 이르는 정도.
#[derive(Clone, PartialEq, Debug)]
pub struct TableFlopReach {
    /// 핸드 하나에서 이 플랍에 이를 확률.
    pub reach: f64,
    /// 클래스마다, 그 자리가 여기까지 오는 행동만 할 확률.
    pub ip: [f64; HandClass::COUNT],
    pub oop: [f64; HandClass::COUNT],
}

/// 자리마다의 번호. 프리플랍에서 행동하는 순서다.
type Index = usize;

#[derive(Clone, Copy)]
enum Next {
    Decision(usize),
    End(usize),
}

/// 2~9명이 앉은 프리플랍 게임.
pub struct TableGame {
    seats: &'static [Seat],
    /// 부모가 자식보다 앞에 온다. 0번이 첫 결정이다.
    decisions: Vec<TableDecision>,
    next: Vec<Vec<Next>>,
    ends: Vec<TableEnd>,
    /// 끝나는 곳마다, 셋이 플랍을 볼 때 승률을 그대로 쓰는 자리. 셋 모두 그대로 쓰면 `None`이다.
    favorites: Vec<Option<Index>>,
    flops: Vec<TableFlop>,
    shares: Shares,
    /// 끝나는 곳마다, 플랍을 풀어 구한 몫. 없으면 `shares.flop`으로 어림한다. 순서도 그것과 같다.
    solved: Vec<Option<[Matrix; 2]>>,
    /// BB가 블라인드와 따로 낸 앤티(bb).
    ante: f64,
}

/// 두 상대가 같은 카드를 드는, 있을 수 없는 경우를 어떻게 할지.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RivalOverlap {
    /// 빼고 센다. 세 자리의 손익을 더하면 0이다. 셋이 앉은 게임에서만 쓸 수 있다.
    Excluded,
    /// 그대로 둔다. 자기와 상대 한 명씩의 겹침만 따진다. 자리가 많아도 쓸 수 있는 어림이고, 폴드한 사람의
    /// 카드는 남은 사람들의 패에 영향을 주지 않는다.
    Ignored,
}

/// 셋이 플랍을 볼 때 누구의 승률을 그대로 쓸지. 나머지의 승률에는 [`TableModel::three_way_factor`]를 곱한다.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ThreeWayFavorite {
    /// 플랍부터 맨 나중에 행동하는 사람.
    LastToAct,
    /// 마지막으로 레이즈한 사람.
    Raiser,
}

/// 셋 이상이 앉은 게임에서 어림하는 것들.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct TableModel {
    /// 둘이 플랍을 볼 때, 먼저 행동하는 자리의 승률에 곱하는 수.
    pub oop_factor: f64,
    /// 셋이 플랍을 볼 때, 승률을 그대로 쓰는 사람을 뺀 둘의 승률에 곱하는 수.
    pub three_way_factor: f64,
    /// 셋이 플랍을 볼 때 승률을 그대로 쓰는 사람.
    pub three_way_favorite: ThreeWayFavorite,
    /// 셋이 앉은 게임에서만 고른다. 넷부터는 언제나 [`RivalOverlap::Ignored`]다.
    pub overlap: RivalOverlap,
}

impl Default for TableModel {
    fn default() -> TableModel {
        TableModel {
            oop_factor: PreflopGame::DEFAULT_OOP_FACTOR,
            three_way_factor: PreflopGame::DEFAULT_OOP_FACTOR,
            three_way_favorite: ThreeWayFavorite::LastToAct,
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
    /// 플랍에서 자기, 앞자리 상대, 뒷자리 상대의 승률만 그대로 쓸 때.
    flop: [Cube; 3],
    /// 상대끼리의 겹침까지 뺐는지. 그러면 폴드한 상대도 `deals`로 센다.
    exact: bool,
}

/// 한 자리의 시점에서 본, 여기까지 올 확률.
#[derive(Clone)]
struct Path {
    /// 자리마다, 그 자리의 클래스마다 여기까지 오는 행동만 할 확률.
    reach: Vec<PerClass>,
    /// 자리마다, 다른 사람의 클래스마다: 그 사람의 카드와 겹치지 않는 패로 여기까지 올 확률.
    seen: Vec<PerClass>,
    /// 자리마다, 여기까지 오는 행동만 할 확률.
    come: Vec<f64>,
}

/// 풀이를 언제 멈출지.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct TableSolveConfig {
    /// 어느 자리든 혼자 전략을 바꿔 한 판에 평균 이만큼(bb)보다 더 벌 수 없으면 멈춘다.
    pub target_gain_bb: f64,
    pub max_iterations: u32,
    /// 상대들이 모두 여기까지 올 확률이 이보다 작은 곳은 열 번에 한 번만 푼다. 그 밖에는 낸 칩을 모두 잃는
    /// 것으로 본다. 자리가 많으면 대부분의 곳이 거의 오지 않는다. 아예 풀지 않으면 안 된다. 누군가 전략을
    /// 바꿔 그곳으로 가면 드문 곳이 아니기 때문이다.
    pub rare: f64,
}

impl Default for TableSolveConfig {
    fn default() -> TableSolveConfig {
        TableSolveConfig {
            target_gain_bb: 0.001,
            max_iterations: 5_000,
            rare: 0.0,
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

    /// 3~9명이 앉은 게임. 플랍 이후는 자리마다의 승률에 `model`의 수를 곱한 비율로 팟을 나눠 어림한다.
    pub fn many(
        players: usize,
        starting_stack: f64,
        actions: &PreflopActions,
        model: &TableModel,
        equities: &ThreeWayEquities,
    ) -> Result<TableGame, PreflopError> {
        if !(3..=Seat::ALL.len()).contains(&players) {
            return Err(PreflopError::InvalidPlayers(players));
        }
        static SEATS: [Seat; 9] = Seat::ALL;
        let seats = &SEATS[SEATS.len() - players..];
        let three = Some((equities, model));
        TableGame::new(seats, starting_stack, actions, model.oop_factor, three)
    }

    /// 올인과 폴드만 하는 3~9명의 게임. BB는 블라인드와 따로 `ante`를 내고 시작하고, 그만큼 적게 걸 수 있다.
    /// 그래서 BB와 다른 두 명이 올인하면 그 둘끼리만 겨루는 사이드 팟이 생긴다.
    pub fn all_in_or_fold(
        players: usize,
        starting_stack: f64,
        ante: f64,
        equities: &ThreeWayEquities,
    ) -> Result<TableGame, PreflopError> {
        let actions = PreflopActions::all_in_or_fold();
        let model = TableModel::default();
        let mut game = TableGame::many(players, starting_stack, &actions, &model, equities)?;
        if !(0.0..=starting_stack - BIG_BLIND).contains(&ante) {
            return Err(PreflopError::InvalidAnte(ante));
        }
        let bb = game.index(Seat::Bb);
        for decision in &mut game.decisions {
            decision.put[bb] += ante;
        }
        for end in &mut game.ends {
            if !end.left.contains(&Seat::Bb) || end.left.len() == 1 {
                end.put[bb] += ante;
            } else if end.left.len() == 2 {
                // BB가 따라올 수 없는 만큼은 올인한 사람이 돌려받는다.
                let shover = end.left.iter().find(|&&seat| seat != Seat::Bb);
                let shover = game.seats.iter().position(|seat| Some(seat) == shover);
                end.put[shover.expect("BB의 상대가 있다")] -= ante;
            }
        }
        game.ante = ante;
        Ok(game)
    }

    fn new(
        seats: &'static [Seat],
        starting_stack: f64,
        actions: &PreflopActions,
        oop_factor: f64,
        three: Option<(&ThreeWayEquities, &TableModel)>,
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
            favorites: Vec::new(),
            flops: Vec::new(),
            shares: Shares::new(seats, oop_factor, three),
            solved: Vec::new(),
            ante: 0.0,
        };
        let favorite = three.map(|(_, model)| model.three_way_favorite);
        game.grow(Hand::deal(seats), starting_stack, actions, favorite);
        game.solved = vec![None; game.ends.len()];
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

    /// 둘이 플랍을 보는 곳 전체. 순서는 [`TableGame::ends`]를 따른다.
    pub fn flops(&self) -> &[TableFlop] {
        &self.flops
    }

    /// [`flops`](TableGame::flops)의 `flop`번째에서 승률 어림 대신 `table`을 쓴다. `None`이면 어림으로
    /// 되돌린다. 표의 SB 자리에는 IP, BB 자리에는 OOP가 들어가고, 값은 IP가 팟에서 얻는 bb다.
    pub fn set_flop_values(
        &mut self,
        flop: usize,
        table: Option<&FlopValueTable>,
    ) -> Result<(), PreflopError> {
        let TableFlop { end, pot, path, .. } = &self.flops[flop];
        let shares = table.map(|table| {
            let mut shares = [vec![[0.0; CLASSES]; CLASSES], vec![[0.0; CLASSES]; CLASSES]];
            for ip in HandClass::all() {
                for oop in HandClass::all() {
                    let value = table.sb_value(ip, oop);
                    if !value.is_finite() {
                        return Err(PreflopError::InvalidTableFlopValue {
                            path: path.clone(),
                            ip,
                            oop,
                        });
                    }
                    let share = value / pot;
                    shares[0][ip.index()][oop.index()] = 1.0 - share;
                    shares[1][oop.index()][ip.index()] = share;
                }
            }
            Ok(shares)
        });
        self.solved[*end] = shares.transpose()?;
        Ok(())
    }

    /// `strategy`를 쓸 때 플랍마다 이르는 정도. 순서는 [`flops`](TableGame::flops)다.
    pub fn flop_reaches(
        &self,
        strategy: &PreflopStrategy,
    ) -> Result<Vec<TableFlopReach>, PreflopError> {
        self.check_shape(strategy)?;
        let mut reaches = Vec::with_capacity(self.flops.len());
        self.visit_ends(
            Next::Decision(0),
            strategy,
            &self.start(),
            &mut |end, path| {
                // 끝나는 곳은 번호 순으로 들른다.
                if let Some(flop) = self.flops.get(reaches.len()).filter(|flop| flop.end == end) {
                    reaches.push(TableFlopReach {
                        reach: self.end_reach(end, path),
                        ip: path.reach[self.index(flop.ip)],
                        oop: path.reach[self.index(flop.oop)],
                    });
                }
            },
        );
        Ok(reaches)
    }

    fn index(&self, seat: Seat) -> Index {
        self.seats
            .iter()
            .position(|&other| other == seat)
            .expect("앉은 자리다")
    }

    /// `hand`에서 이어지는 트리를 붙인다.
    fn grow(
        &mut self,
        hand: Hand,
        stack: f64,
        actions: &PreflopActions,
        favorite: Option<ThreeWayFavorite>,
    ) -> Next {
        let left: Vec<Seat> = hand.left().map(|index| self.seats[index]).collect();
        let Some(&index) = hand.waiting.front().filter(|_| left.len() > 1) else {
            if let ([first, second], true) = (&left[..], hand.stage != Stage::AllIn) {
                let order = |seat| flop_order(self.seats, seat);
                let (oop, ip) = if order(*first) < order(*second) {
                    (*first, *second)
                } else {
                    (*second, *first)
                };
                self.flops.push(TableFlop {
                    end: self.ends.len(),
                    path: hand.path.clone(),
                    pot: hand.put.iter().sum(),
                    effective_stack: stack - hand.highest(),
                    ip,
                    oop,
                    aggressor: hand.raiser.map(|index| {
                        if self.seats[index] == ip {
                            Player::Ip
                        } else {
                            Player::Oop
                        }
                    }),
                });
            }
            let three_see_flop = left.len() == 3 && hand.stage != Stage::AllIn;
            self.favorites.push(match favorite {
                Some(ThreeWayFavorite::LastToAct) if three_see_flop => hand
                    .left()
                    .max_by_key(|&index| flop_order(self.seats, self.seats[index])),
                Some(ThreeWayFavorite::Raiser) if three_see_flop => hand.raiser,
                _ => None,
            });
            self.ends.push(TableEnd {
                path: hand.path,
                put: hand.put,
                left,
                all_in: hand.stage == Stage::AllIn,
            });
            return Next::End(self.ends.len() - 1);
        };
        let seat = self.seats[index];
        let options = hand.options(seat, stack, actions);
        if options == [PreflopAction::Fold] {
            let hand = hand.after(PreflopAction::Fold, stack);
            return self.grow(hand, stack, actions, favorite);
        }
        let decision = self.decisions.len();
        self.decisions.push(TableDecision {
            path: hand.path.clone(),
            seat,
            actions: options.clone(),
            put: hand.put.clone(),
        });
        self.next.push(Vec::new());
        for action in options {
            let next = self.grow(hand.after(action, stack), stack, actions, favorite);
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
    /// 마지막으로 올린 자리.
    raiser: Option<Index>,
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

impl Hand {
    /// 다음 사람이 할 수 있는 행동.
    fn options(&self, seat: Seat, stack: f64, actions: &PreflopActions) -> Vec<PreflopAction> {
        use PreflopAction::{AllIn, Call, Check, Fold, Limp, RaiseTo};

        let highest = self.highest();
        let matched = self.left().filter(|&index| self.put[index] == highest);
        if matched.count() >= MAX_PLAYERS_LEFT {
            let all_in = match self.stage {
                Stage::Opened => actions.versus_open_raise.all_in,
                Stage::ThreeBet => actions.versus_three_bet.all_in,
                _ => false,
            };
            return iter::once(Fold).chain(all_in.then_some(AllIn)).collect();
        }
        let raise = |size: Option<f64>| size.filter(|&size| size < stack).map(RaiseTo);
        let respond = |response: RaiseResponse, reraise: Option<PreflopAction>| {
            iter::once(Fold)
                .chain(response.call.then_some(Call))
                .chain(reraise)
                .chain(response.all_in.then_some(AllIn))
                .collect()
        };
        match self.stage {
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

    fn highest(&self) -> f64 {
        self.put.iter().copied().fold(0.0, f64::max)
    }

    /// 블라인드만 낸 상태.
    fn deal(seats: &[Seat]) -> Hand {
        Hand {
            path: String::new(),
            put: seats
                .iter()
                .map(|seat| match seat {
                    Seat::Sb => SMALL_BLIND,
                    Seat::Bb => BIG_BLIND,
                    _ => 0.0,
                })
                .collect(),
            folded: vec![false; seats.len()],
            waiting: (0..seats.len()).collect(),
            stage: Stage::Blinds,
            raiser: None,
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
            PreflopAction::Call => hand.put[index] = self.highest(),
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
        self.raiser = Some(index);
        self.waiting = (1..count)
            .map(|step| (index + step) % count)
            .filter(|&other| !self.folded[other])
            .collect();
    }
}

/// 플랍부터 행동하는 순서. 작을수록 먼저다. 둘이 앉으면 SB가 버튼이다.
fn flop_order(seats: &[Seat], seat: Seat) -> usize {
    match seat {
        Seat::Sb if seats.len() > 2 => 0,
        Seat::Bb => 1,
        _ => 2 + seat as usize,
    }
}

impl Shares {
    fn new(
        seats: &[Seat],
        oop_factor: f64,
        three: Option<(&ThreeWayEquities, &TableModel)>,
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
                let exact = seats.len() == 3 && model.overlap == RivalOverlap::Excluded;
                let deals = if exact {
                    dealt_apart()
                } else {
                    cube(|own, first, second| {
                        deals[first.index()][own.index()] * deals[second.index()][own.index()]
                    })
                };
                ThreeWayShares::new(model.three_way_factor, equities, deals, exact)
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
    fn new(factor: f64, equities: &ThreeWayEquities, deals: Cube, exact: bool) -> ThreeWayShares {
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
        ThreeWayShares {
            all_in: table([1.0; 3]),
            flop: array::from_fn(|favorite| {
                table(array::from_fn(
                    |index| {
                        if index == favorite { 1.0 } else { factor }
                    },
                ))
            }),
            deals,
            exact,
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

    /// 셋이 남았을 때의 몫. `favorite`은 [`shares_of_two`](ThreeWayShares::shares_of_two)와 같다.
    fn shares(&self, favorite: Option<usize>) -> &Cube {
        favorite.map_or(&self.all_in, |at| &self.flop[at])
    }

    /// 두 상대와 셋이 남았을 때 얻는 몫. 상대들의 도달 확률로 가중한다. `favorite`은 승률을 그대로
    /// 쓰는 사람(자기, 앞자리 상대, 뒷자리 상대)이고, 올인했으면 `None`이다.
    fn shares_of_two(&self, favorite: Option<usize>, [first, second]: [&PerClass; 2]) -> PerClass {
        let held = |reach: &PerClass| reach.iter().filter(|&&chance| chance > 0.0).count();
        // 두 상대를 바꿔 불러도 같다. 드는 클래스가 적은 쪽을 바깥에서 돌면 빨리 끝난다.
        let (outer, inner, favorite) = if held(second) < held(first) {
            (second, first, favorite.map(|at| [0, 2, 1][at]))
        } else {
            (first, second, favorite)
        };
        let shares = self.shares(favorite);
        ThreeWayShares::total(
            outer,
            |own, class, reach, cells| {
                for (cell, share) in cells.iter_mut().zip(&shares[own][class]) {
                    *cell += reach * share;
                }
            },
            |_, class| inner[class],
        )
    }
}

struct Worth {
    /// 모두 주어진 전략을 쓸 때.
    average: PerClass,
    /// 이 자리만 best response를 쓸 때.
    best: PerClass,
}

impl Worth {
    fn gain(&self) -> f64 {
        mean(&self.best) - mean(&self.average)
    }
}

/// 결정마다의 값을 채울 곳.
type Report = [Mutex<Option<DecisionValues>>];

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
        // 첫 반복에서만 쓰이게 아주 작은 후회로 넣는다. 크게 넣으면 드물게 오는 곳에 출발점이 오래 남는다.
        let totals = start.frequencies.iter().map(|frequencies| Totals {
            regrets: frequencies
                .iter()
                .map(|action| action.map(|frequency| 1e-12 * frequency))
                .collect(),
            ..Totals::new(frequencies.len())
        });
        self.run(totals.collect(), config)
    }

    fn run(
        &self,
        totals: Vec<Totals>,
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
        let mut totals: Vec<Mutex<Totals>> = totals.into_iter().map(Mutex::new).collect();
        let start = self.start();
        let mut iterations = 0;
        loop {
            iterations += 1;
            let discount = Discount::at(iterations);
            let is_last = iterations == config.max_iterations;
            let is_check = is_last || iterations % CHECK_INTERVAL == 0;
            let rare = if is_check { 0.0 } else { config.rare };
            for hero in 0..self.seats.len() {
                self.update(Next::Decision(0), hero, discount, &totals, &start, rare);
            }
            if is_check {
                let frequencies = totals.iter_mut().map(|totals| {
                    let totals = totals.get_mut().expect("풀다가 패닉하지 않는다");
                    proportions(&totals.strategy)
                });
                let strategy = PreflopStrategy {
                    frequencies: frequencies.collect(),
                };
                let judge =
                    |hero| self.judge(Next::Decision(0), hero, &strategy, None, &start, 0.0);
                let worths: Vec<Worth> = (0..self.seats.len()).map(judge).collect();
                if is_last || worths.iter().all(|worth| worth.gain() <= target) {
                    return Ok(TableSolution {
                        values: self.measure(&strategy),
                        strategy,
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

    /// 아무도 행동하지 않았을 때.
    fn start(&self) -> Path {
        let reach = [1.0; CLASSES];
        Path {
            reach: vec![reach; self.seats.len()],
            seen: vec![weigh(&self.shares.deals, &reach); self.seats.len()],
            come: vec![1.0; self.seats.len()],
        }
    }

    /// `seat`가 클래스마다 `frequencies`의 빈도로 고르는 행동을 한 다음. `seat` 자신의 시점에서만 볼 것이면
    /// 상대에게 보이는 확률은 고치지 않는다.
    fn take(&self, path: &Path, seat: Index, frequencies: &PerClass, own: bool) -> Path {
        let mut path = path.clone();
        path.reach[seat] = product(&path.reach[seat], frequencies);
        if !own {
            path.seen[seat] = weigh(&self.shares.deals, &path.reach[seat]);
            path.come[seat] = mean(&path.reach[seat]);
        }
        path
    }

    /// `hero`의 상대들이 모두 여기까지 올 확률. 카드의 겹침은 보지 않는다.
    fn chance(&self, hero: Index, path: &Path) -> f64 {
        self.rivals(hero).map(|rival| path.come[rival]).product()
    }

    /// [`chance`](TableGame::chance)가 `limit`보다 작은지.
    fn is_rare(&self, hero: Index, path: &Path, limit: f64) -> bool {
        self.chance(hero, path) < limit
    }

    /// `hero`가 `put`을 잃고 끝날 때의 값.
    fn lose(&self, put: f64, hero: Index, path: &Path) -> PerClass {
        self.arrive(hero, path).map(|chance| -put * chance)
    }

    /// 상대끼리의 겹침까지 빼는 표. 어림할 때는 `None`이다.
    fn exact(&self) -> Option<&ThreeWayShares> {
        self.shares.three.as_ref().filter(|three| three.exact)
    }

    /// `hero`의 클래스마다, 나머지 자리가 모두 `path`대로 여기까지 올 확률.
    fn arrive(&self, hero: Index, path: &Path) -> PerClass {
        if let Some(three) = self.exact() {
            let mut rivals = self.rivals(hero).map(|index| &path.reach[index]);
            let mut next = || rivals.next().expect("상대가 둘이다");
            return three.versus_one(next(), next(), |_, _| 1.0);
        }
        self.all_come(self.rivals(hero), path)
    }

    /// `seats`가 모두 여기까지 올 확률. 서로의 겹침은 보지 않는다.
    fn all_come(&self, mut seats: impl Iterator<Item = Index>, path: &Path) -> PerClass {
        let Some(first) = seats.next() else {
            return [1.0; CLASSES];
        };
        seats.fold(path.seen[first], |come, seat| {
            product(&come, &path.seen[seat])
        })
    }

    /// `end`에서 `hero`가 `rival`과 둘이 남았을 때의 몫. 상대의 클래스, 자기 클래스 순이다.
    fn versus_shares(&self, end: usize, hero: Index, rival: Index) -> &Matrix {
        if self.ends[end].all_in {
            return &self.shares.all_in;
        }
        let order = |index: Index| flop_order(self.seats, self.seats[index]);
        let in_position = usize::from(order(hero) > order(rival));
        match &self.solved[end] {
            Some(shares) => &shares[in_position],
            None => &self.shares.flop[in_position],
        }
    }

    /// 셋이 남은 `end`에서 승률을 그대로 쓰는 사람이 `players`의 몇 번째인지. 셋 모두 그대로 쓰면 `None`이다.
    fn favorite(&self, end: usize, players: [Index; 3]) -> Option<usize> {
        let favorite = self.favorites[end]?;
        players.iter().position(|&index| index == favorite)
    }

    /// 앤티를 내서 남보다 적게 걸 수 있는 자리인지.
    fn is_short(&self, seat: Index) -> bool {
        self.ante > 0.0 && self.seats[seat] == Seat::Bb
    }

    /// `rival`과 `others`가 모두 여기까지 올 확률에 `value(자기 클래스, rival의 클래스)`를 곱한 합.
    fn against(
        &self,
        rival: Index,
        others: &[Index],
        path: &Path,
        value: impl Fn(usize, usize) -> f64 + Sync,
    ) -> PerClass {
        if let Some(three) = self.exact() {
            return three.versus_one(&path.reach[others[0]], &path.reach[rival], value);
        }
        let mut out = [0.0; CLASSES];
        let deals = &self.shares.deals;
        for ((class, &chance), deals) in path.reach[rival].iter().enumerate().zip(deals) {
            if chance > 0.0 {
                for (own, out) in out.iter_mut().enumerate() {
                    *out += chance * deals[own] * value(own, class);
                }
            }
        }
        product(&out, &self.all_come(others.iter().copied(), path))
    }

    /// 끝난 곳의 값. 상대들의 도달 확률로 가중한 손익이다.
    fn settle(&self, at: usize, hero: Index, path: &Path, rare: f64) -> PerClass {
        let end = &self.ends[at];
        let pot: f64 = end.put.iter().sum();
        let put = end.put[hero];
        // 셋이 올인한 뒤라 폴드하는 수밖에 없었던 자리다.
        if !end.left.contains(&self.seats[hero]) {
            return self.lose(put, hero, path);
        }
        let (playing, folded): (Vec<Index>, Vec<Index>) = self
            .rivals(hero)
            .partition(|&index| end.left.contains(&self.seats[index]));
        let versus = |rival: Index| {
            let shares = self.versus_shares(at, hero, rival);
            move |own: usize, class: usize| pot * shares[class][own] - put
        };
        match playing[..] {
            [] => self.arrive(hero, path).map(|chance| (pot - put) * chance),
            [rival] => self.against(rival, &folded, path, versus(rival)),
            [first, second] => {
                let three = self.shares.three.as_ref().expect("셋이 앉았다");
                if self.is_rare(hero, path, rare) {
                    return self.lose(put, hero, path);
                }
                // BB의 앤티만큼은 나머지 둘이 더 걸었다.
                let bb = [first, second]
                    .into_iter()
                    .find(|&rival| self.is_short(rival));
                let side = if bb.is_some() || self.is_short(hero) {
                    2.0 * self.ante
                } else {
                    0.0
                };
                let favorite = self.favorite(at, [hero, first, second]);
                let rivals = [&path.reach[first], &path.reach[second]];
                let folds = self.all_come(folded.iter().copied(), path);
                let mut out = product(&three.shares_of_two(favorite, rivals), &folds);
                for (out, come) in out.iter_mut().zip(self.arrive(hero, path)) {
                    *out = (pot - side) * *out - put * come;
                }
                if let Some(bb) = bb {
                    let rival = first + second - bb;
                    let others: Vec<Index> = folded.iter().copied().chain([bb]).collect();
                    let shares = self.versus_shares(at, hero, rival);
                    let won =
                        self.against(rival, &others, path, |own, class| side * shares[class][own]);
                    for (out, won) in out.iter_mut().zip(won) {
                        *out += won;
                    }
                }
                out
            }
            _ => unreachable!("셋까지만 남는다"),
        }
    }

    /// 결정 하나에서 행동마다 이어지는 곳의 값. 자기가 폴드하면 뒤는 보지 않아도 된다.
    fn follow<T: Send>(
        &self,
        decision: usize,
        strategy: &[PerClass],
        hero: Index,
        path: &Path,
        fold: impl Fn(PerClass) -> T + Sync,
        visit: impl Fn(Next, &Path) -> T + Sync,
    ) -> Vec<T> {
        let TableDecision {
            seat, actions, put, ..
        } = &self.decisions[decision];
        let seat = self.index(*seat);
        let step = |action: usize| {
            if seat == hero && actions[action] == PreflopAction::Fold {
                return fold(self.lose(put[hero], hero, path));
            }
            let path = self.take(path, seat, &strategy[action], seat == hero);
            visit(self.next[decision][action], &path)
        };
        (0..actions.len()).into_par_iter().map(step).collect()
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
        totals: &[Mutex<Totals>],
        path: &Path,
        rare: f64,
    ) -> PerClass {
        let index = match node {
            Next::Decision(index) => index,
            Next::End(end) => return self.settle(end, hero, path, rare),
        };
        if self.is_rare(hero, path, rare) {
            return self.lose(self.decisions[index].put[hero], hero, path);
        }
        let lock = || totals[index].lock().expect("풀다가 패닉하지 않는다");
        let strategy = proportions(&lock().regrets);
        let action_values = self.follow(
            index,
            &strategy,
            hero,
            path,
            |values| values,
            |next, path| self.update(next, hero, discount, totals, path, rare),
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
        let mut totals = lock();
        for (action, values) in action_values.iter().enumerate() {
            for class in 0..CLASSES {
                let regret = &mut totals.regrets[action][class];
                let factor = discount.regret_factor(*regret);
                *regret = *regret * factor + values[class] - node_values[class];
                let sum = &mut totals.strategy[action][class];
                *sum = *sum * discount.strategy + path.reach[hero][class] * strategy[action][class];
            }
        }
        node_values
    }

    fn measure(&self, strategy: &PreflopStrategy) -> TableValues {
        let (worths, decisions) = self.judge_all(strategy, 0.0);
        let mut end_reaches = vec![0.0; self.ends.len()];
        self.visit_ends(
            Next::Decision(0),
            strategy,
            &self.start(),
            &mut |end, path| {
                end_reaches[end] = self.end_reach(end, path);
            },
        );
        TableValues {
            average_evs: worths.iter().map(|worth| mean(&worth.average)).collect(),
            deviation_gains: worths.iter().map(Worth::gain).collect(),
            decisions: decisions
                .into_iter()
                .map(|values| values.expect("모든 결정에는 주인이 있다"))
                .collect(),
            end_reaches,
        }
    }

    /// 자리마다의 값과 결정마다의 값. 상대들이 모두 올 확률이 `rare`보다 작은 곳은 낸 칩을 모두 잃는 것으로
    /// 보고, 그 밑의 결정은 `None`으로 둔다.
    fn judge_all(
        &self,
        strategy: &PreflopStrategy,
        rare: f64,
    ) -> (Vec<Worth>, Vec<Option<DecisionValues>>) {
        let start = self.start();
        let report: Vec<_> = self.decisions.iter().map(|_| Mutex::new(None)).collect();
        let judge = |hero| {
            let first = Next::Decision(0);
            self.judge(first, hero, strategy, Some(&report), &start, rare)
        };
        let worths = (0..self.seats.len()).map(judge).collect();
        let report = report.into_iter();
        let decisions = report.map(|d| d.into_inner().expect("재다가 패닉하지 않는다"));
        (worths, decisions.collect())
    }

    /// 한 번 순회하며 `hero`의 결정들을 `report`에 채운다.
    fn judge(
        &self,
        node: Next,
        hero: Index,
        strategy: &PreflopStrategy,
        report: Option<&Report>,
        path: &Path,
        rare: f64,
    ) -> Worth {
        let settled = |values| Worth {
            average: values,
            best: values,
        };
        let index = match node {
            Next::Decision(index) => index,
            Next::End(end) => return settled(self.settle(end, hero, path, rare)),
        };
        if self.is_rare(hero, path, rare) {
            return settled(self.lose(self.decisions[index].put[hero], hero, path));
        }
        // 드문 결정일수록 그 밑의 가지는 더 드물다. 밑을 같은 기준으로 자르면 행동의 EV가 엉뚱해지므로, 이
        // 결정에 이르렀을 때를 기준으로 드문 가지만 자른다.
        let rare = if self.index(self.decisions[index].seat) == hero {
            rare.min(RARE_BELOW * self.chance(hero, path))
        } else {
            rare
        };
        let frequencies = &strategy.frequencies[index];
        let worths = self.follow(index, frequencies, hero, path, settled, |next, path| {
            self.judge(next, hero, strategy, report, path, rare)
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
        let Some(report) = report else {
            return worth;
        };
        let arrive = self.arrive(hero, path);
        let class_reach: PerClass = array::from_fn(|class| {
            let hand_class = HandClass::from_index(class).expect("169 미만이다");
            dealt(hand_class) * path.reach[hero][class] * arrive[class]
        });
        let total = sum(&class_reach);
        let values = DecisionValues {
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
        };
        *report[index].lock().expect("재다가 패닉하지 않는다") = Some(values);
        worth
    }

    /// 핸드가 `end`에서 끝날 확률. 남은 자리 가운데 맨 앞의 시점에서 본 것이다.
    fn end_reach(&self, end: usize, path: &Path) -> f64 {
        let hero = self.index(self.ends[end].left[0]);
        let arrive = product(&self.arrive(hero, path), &path.reach[hero]);
        HandClass::all()
            .map(|class| dealt(class) * arrive[class.index()])
            .sum()
    }

    /// 끝나는 곳을 번호 순으로 모두 들른다.
    fn visit_ends(
        &self,
        node: Next,
        strategy: &PreflopStrategy,
        path: &Path,
        visit: &mut impl FnMut(usize, &Path),
    ) {
        match node {
            Next::End(end) => visit(end, path),
            Next::Decision(index) => {
                let seat = self.index(self.decisions[index].seat);
                for (&next, frequencies) in
                    self.next[index].iter().zip(&strategy.frequencies[index])
                {
                    let path = self.take(path, seat, frequencies, false);
                    self.visit_ends(next, strategy, &path, visit);
                }
            }
        }
    }
}

/// 받을 확률로 가중한 평균.
fn mean(values: &PerClass) -> f64 {
    HandClass::all()
        .map(|class| dealt(class) * values[class.index()])
        .sum()
}

/// 이 클래스를 받을 확률.
fn dealt(class: HandClass) -> f64 {
    class.combo_count() as f64 / 1326.0
}
