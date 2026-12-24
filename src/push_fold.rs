//! 2인 올인·폴드 게임의 평가와 풀이.
//!
//! 스몰 블라인드(SB, 0.5bb)는 올인이나 폴드, 빅 블라인드(BB, 1bb)는 올인을 받으면 콜이나 폴드만
//! 한다. 앤티는 없고 두 플레이어의 시작 스택은 같다. 올인을 콜하면 보드 5장만 남으므로 플랍 이후의
//! 가치는 [`all_in_matchup`]의 에퀴티로 정확히 정해진다.
//!
//! 전략은 핸드 클래스 169종마다의 빈도다. 두 플레이어의 클래스 쌍에는 카드가 겹치지 않는 콤보 쌍의
//! 수를 가중치로 둔다.
//!
//! # 값의 기준
//!
//! EV는 모두 핸드를 시작할 때(블라인드를 내기 전)의 칩을 0으로 둔 손익(bb)이다. 그래서 SB의 폴드는
//! -0.5, BB의 폴드는 -1이다. 포스트플랍 결과의 EV는 지금 폴드할 때가 0이라 기준이 다르다.

use std::fmt;
use std::time::{Duration, Instant};

use crate::all_in::all_in_matchup;
use crate::dcfr::Discount;
use crate::hand_class::HandClass;

const CLASSES: usize = HandClass::COUNT;
pub(crate) const SMALL_BLIND: f64 = 0.5;
pub(crate) const BIG_BLIND: f64 = 1.0;
/// exploitability의 기준인 시작 팟.
pub(crate) const STARTING_POT: f64 = SMALL_BLIND + BIG_BLIND;
/// 이보다 크면 f64의 반올림이 목표 exploitability만 한 블라인드 손익을 가릴 수 있다.
pub(crate) const MAX_STARTING_STACK: f64 = 1e9;
/// 포스트플랍 풀이와 같이 이 간격마다 exploitability를 계산한다.
pub(crate) const CHECK_INTERVAL: u32 = 10;

/// 핸드 클래스마다 값 하나. 순서는 [`HandClass::index`]다.
type PerClass = [f64; CLASSES];

/// 두 플레이어의 전략. 배열의 순서는 [`HandClass::index`]이고 값은 0~1이다.
#[derive(Clone, PartialEq, Debug)]
pub struct PushFoldStrategy {
    /// SB가 올인하는 빈도. 나머지는 폴드다.
    pub all_in: [f64; HandClass::COUNT],
    /// 올인을 받은 BB가 콜하는 빈도. 나머지는 폴드다.
    pub call: [f64; HandClass::COUNT],
}

/// 한 전략에서 계산한 값. EV는 핸드를 시작할 때의 칩을 0으로 둔 손익(bb)이고, 배열의 순서는
/// [`HandClass::index`]다.
#[derive(Clone, PartialEq, Debug)]
pub struct PushFoldValues {
    /// BB가 주어진 전략을 쓸 때 SB의 올인 EV.
    pub all_in_ev: [f64; HandClass::COUNT],
    /// SB가 주어진 전략을 쓸 때, 올인을 받은 BB의 콜 EV. SB가 그 클래스를 상대로 올인하는 일이
    /// 없으면 `None`이다.
    pub call_ev: [Option<f64>; HandClass::COUNT],
    /// 두 플레이어가 주어진 전략을 쓸 때 SB의 평균 손익. 모든 콤보 쌍의 확률이 같다.
    pub sb_average_ev: f64,
    /// 같은 때 BB의 평균 손익. SB가 폴드한 핸드도 포함한다. BB의 시점에서 따로 더한 값이다.
    pub bb_average_ev: f64,
    /// BB가 주어진 전략을 쓸 때 SB가 best response로 얻는 평균 손익.
    pub sb_best_response_ev: f64,
    /// SB가 주어진 전략을 쓸 때 BB가 best response로 얻는 평균 손익.
    pub bb_best_response_ev: f64,
    /// 시작 팟(1.5bb) 대비 비율.
    ///
    /// 포스트플랍과 같은 정의다. 두 플레이어가 각각 상대의 전략을 완벽히 공략했을 때의 평균 손익을
    /// 더해 **절반으로 나누고** 시작 팟으로 나눈다. 손익의 합이 0이라, 두 사람이 best response로
    /// 바꿔 더 얻는 양의 평균과 같다. 0이면 내시 균형이다.
    pub exploitability: f64,
    /// SB가 받은 패 전체에서 올인하는 빈도.
    pub average_all_in: f64,
    /// 올인을 받았을 때 BB가 콜하는 빈도. SB가 올인하는 일이 없으면 0이다.
    pub average_call: f64,
}

impl PushFoldValues {
    /// SB가 폴드할 때의 EV.
    pub const SB_FOLD_EV: f64 = -SMALL_BLIND;
    /// 올인을 받은 BB가 폴드할 때의 EV.
    pub const BB_FOLD_EV: f64 = -BIG_BLIND;
}

/// 풀 올인·폴드 게임의 설정.
#[derive(Clone, PartialEq, Debug)]
pub struct PushFoldConfig {
    /// 두 플레이어의 시작 스택(bb). 블라인드를 내기 전의 칩이다.
    pub starting_stack: f64,
    /// 이 값 이하가 되면 멈춘다. 시작 팟(1.5bb) 대비 비율이다.
    pub target_exploitability: f64,
    pub max_iterations: u32,
}

/// 풀이 설정만 채운 기본값이다. 시작 스택은 비어 있어 직접 넣어야 한다.
///
/// 목표가 0.05%이면 두 행동의 EV가 비슷한 핸드 클래스의 빈도가 덜 수렴해, 더 많이 하는 행동이 균형과
/// 다를 수 있다. 0.00001%까지 풀어도 0.1초가 안 걸리므로 낮게 둔다.
impl Default for PushFoldConfig {
    fn default() -> PushFoldConfig {
        PushFoldConfig {
            starting_stack: 0.0,
            target_exploitability: 1e-7,
            max_iterations: 10_000,
        }
    }
}

/// 올인·폴드 게임의 설정이나 전략이 잘못됐을 때의 오류.
#[derive(Clone, PartialEq, Debug)]
pub enum PushFoldError {
    InvalidStartingStack(f64),
    InvalidTargetExploitability(f64),
    ZeroMaxIterations,
    /// 전략의 빈도가 0~1이 아니다.
    InvalidFrequency {
        hand_class: HandClass,
        frequency: f64,
    },
}

impl fmt::Display for PushFoldError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PushFoldError::InvalidStartingStack(value) => write!(
                f,
                "시작 스택은 빅 블라인드인 {BIG_BLIND}bb 이상 {MAX_STARTING_STACK}bb 이하여야 \
                 합니다: {value}"
            ),
            PushFoldError::InvalidTargetExploitability(value) => {
                write!(f, "목표 exploitability는 0 이상이어야 합니다: {value}")
            }
            PushFoldError::ZeroMaxIterations => f.write_str("최대 반복 횟수는 1 이상이어야 합니다"),
            PushFoldError::InvalidFrequency {
                hand_class,
                frequency,
            } => write!(f, "{hand_class}의 빈도는 0~1이어야 합니다: {frequency}"),
        }
    }
}

impl std::error::Error for PushFoldError {}

/// 풀이 결과.
#[derive(Clone, PartialEq, Debug)]
pub struct PushFoldSolution {
    /// DCFR의 평균 전략.
    pub strategy: PushFoldStrategy,
    /// `strategy`에서 계산한 값.
    pub values: PushFoldValues,
    /// 멈출 때까지 돈 반복 횟수.
    pub iterations: u32,
    /// 총 풀이 시간.
    pub solve_time: Duration,
}

/// 올인·폴드 게임을 DCFR로 푼다. 목표 exploitability 이하가 되거나 최대 반복 횟수에 닿으면
/// 멈춘다. 목표에 닿았는지는 결과의 exploitability로 확인한다.
pub fn solve_push_fold(config: &PushFoldConfig) -> Result<PushFoldSolution, PushFoldError> {
    let started = Instant::now();
    let game = Game::new(config.starting_stack)?;
    let target = config.target_exploitability;
    if !(target.is_finite() && target >= 0.0) {
        return Err(PushFoldError::InvalidTargetExploitability(target));
    }
    if config.max_iterations == 0 {
        return Err(PushFoldError::ZeroMaxIterations);
    }

    let mut sb = Decision::new();
    let mut bb = Decision::new();
    let mut iterations = 0;
    loop {
        iterations += 1;
        let discount = Discount::at(iterations);
        let all_in = game.all_in_values(&bb.current());
        sb.update(discount, |a| {
            [game.pair_totals[a] * PushFoldValues::SB_FOLD_EV, all_in[a]]
        });
        // BB는 방금 갱신한 SB의 전략을 상대한다. 포스트플랍 풀이도 이 순서다.
        let (reach, call) = game.call_values(&sb.current());
        bb.update(discount, |b| {
            [reach[b] * PushFoldValues::BB_FOLD_EV, call[b]]
        });

        let is_last = iterations == config.max_iterations;
        if is_last || iterations % CHECK_INTERVAL == 0 {
            let strategy = PushFoldStrategy {
                all_in: sb.average(),
                call: bb.average(),
            };
            let values = game.evaluate(&strategy);
            if is_last || values.exploitability <= target {
                return Ok(PushFoldSolution {
                    strategy,
                    values,
                    iterations,
                    solve_time: started.elapsed(),
                });
            }
        }
    }
}

/// 풀이와 상관없이, 주어진 전략의 행동별 EV와 평균 손익, exploitability를 구한다.
pub fn evaluate_push_fold(
    starting_stack: f64,
    strategy: &PushFoldStrategy,
) -> Result<PushFoldValues, PushFoldError> {
    let game = Game::new(starting_stack)?;
    for frequencies in [&strategy.all_in, &strategy.call] {
        for (hand_class, &frequency) in HandClass::all().zip(frequencies) {
            if !(0.0..=1.0).contains(&frequency) {
                return Err(PushFoldError::InvalidFrequency {
                    hand_class,
                    frequency,
                });
            }
        }
    }
    Ok(game.evaluate(strategy))
}

/// 시작 스택 하나의 게임. 행렬은 행 플레이어의 클래스, 상대의 클래스 순이다.
struct Game {
    /// 카드가 겹치지 않는 콤보 쌍의 수.
    pairs: Vec<PerClass>,
    /// `pairs`에 올인하고 콜했을 때 행 플레이어의 손익을 곱한 값. 두 플레이어 모두 자기 클래스의
    /// 행에서 자기 에퀴티로 구한 값을 읽는다.
    showdown: Vec<PerClass>,
    /// `pairs`의 행마다의 합.
    pair_totals: PerClass,
}

impl Game {
    fn new(starting_stack: f64) -> Result<Game, PushFoldError> {
        if !(BIG_BLIND..=MAX_STARTING_STACK).contains(&starting_stack) {
            return Err(PushFoldError::InvalidStartingStack(starting_stack));
        }
        let mut pairs = vec![[0.0; CLASSES]; CLASSES];
        let mut showdown = vec![[0.0; CLASSES]; CLASSES];
        for a in HandClass::all() {
            for b in HandClass::all() {
                let matchup = all_in_matchup(a, b);
                let count = f64::from(matchup.combo_pairs);
                let profit = 2.0 * starting_stack * matchup.equity() - starting_stack;
                pairs[a.index()][b.index()] = count;
                showdown[a.index()][b.index()] = count * profit;
            }
        }
        let pair_totals = std::array::from_fn(|a| pairs[a].iter().sum());
        Ok(Game {
            pairs,
            showdown,
            pair_totals,
        })
    }

    /// SB의 클래스마다, 올인했을 때의 손익을 콤보 쌍마다 더한 값.
    fn all_in_values(&self, call: &PerClass) -> PerClass {
        std::array::from_fn(|a| {
            let row = self.pairs[a].iter().zip(&self.showdown[a]).zip(call);
            row.map(|((pairs, showdown), call)| pairs * (1.0 - call) * BIG_BLIND + call * showdown)
                .sum()
        })
    }

    /// BB의 클래스마다, SB가 올인하는 콤보 쌍의 수와 그때 콜한 손익을 더한 값.
    fn call_values(&self, all_in: &PerClass) -> (PerClass, PerClass) {
        (
            std::array::from_fn(|b| dot(&self.pairs[b], all_in)),
            std::array::from_fn(|b| dot(&self.showdown[b], all_in)),
        )
    }

    fn evaluate(&self, strategy: &PushFoldStrategy) -> PushFoldValues {
        let PushFoldStrategy { all_in, call } = strategy;
        let total: f64 = self.pair_totals.iter().sum();

        let all_in_values = self.all_in_values(call);
        let mut sb_average = 0.0;
        let mut sb_best = 0.0;
        for a in 0..CLASSES {
            let fold = self.pair_totals[a] * PushFoldValues::SB_FOLD_EV;
            sb_average += (1.0 - all_in[a]) * fold + all_in[a] * all_in_values[a];
            sb_best += fold.max(all_in_values[a]);
        }

        let (reach, call_values) = self.call_values(all_in);
        let mut bb_average = 0.0;
        let mut bb_best = 0.0;
        for b in 0..CLASSES {
            // SB가 폴드하면 BB는 고를 것 없이 SB의 블라인드를 얻는다.
            let sb_folds = (self.pair_totals[b] - reach[b]) * SMALL_BLIND;
            let fold = reach[b] * PushFoldValues::BB_FOLD_EV;
            bb_average += sb_folds + (1.0 - call[b]) * fold + call[b] * call_values[b];
            bb_best += sb_folds + fold.max(call_values[b]);
        }

        let all_in_pairs: f64 = reach.iter().sum();
        let sb_best_response_ev = sb_best / total;
        let bb_best_response_ev = bb_best / total;
        PushFoldValues {
            all_in_ev: std::array::from_fn(|a| all_in_values[a] / self.pair_totals[a]),
            call_ev: std::array::from_fn(|b| (reach[b] > 0.0).then(|| call_values[b] / reach[b])),
            sb_average_ev: sb_average / total,
            bb_average_ev: bb_average / total,
            sb_best_response_ev,
            bb_best_response_ev,
            exploitability: (sb_best_response_ev + bb_best_response_ev) / 2.0 / STARTING_POT,
            average_all_in: all_in_pairs / total,
            average_call: if all_in_pairs > 0.0 {
                dot(&reach, call) / all_in_pairs
            } else {
                0.0
            },
        }
    }
}

fn dot(a: &PerClass, b: &PerClass) -> f64 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

/// 한 플레이어의 누적값. 행동은 폴드, 그리고 폴드가 아닌 행동(올인이나 콜) 순이다.
struct Decision {
    regrets: Vec<[f64; 2]>,
    strategy_sum: Vec<[f64; 2]>,
}

impl Decision {
    fn new() -> Decision {
        Decision {
            regrets: vec![[0.0; 2]; CLASSES],
            strategy_sum: vec![[0.0; 2]; CLASSES],
        }
    }

    /// 다음 반복에서 쓸, 폴드하지 않는 빈도.
    fn current(&self) -> PerClass {
        std::array::from_fn(|class| play_frequency(self.regrets[class]))
    }

    /// 평균 전략의 폴드하지 않는 빈도.
    fn average(&self) -> PerClass {
        std::array::from_fn(|class| play_frequency(self.strategy_sum[class]))
    }

    /// `values`는 클래스의 행동별 counterfactual value다. 두 플레이어 모두 자기 결정 앞에 다른
    /// 결정이 없어, 평균 전략에 더할 때 곱할 자기 도달 확률은 언제나 1이다.
    fn update(&mut self, discount: Discount, values: impl Fn(usize) -> [f64; 2]) {
        for (class, (regrets, sums)) in self
            .regrets
            .iter_mut()
            .zip(&mut self.strategy_sum)
            .enumerate()
        {
            let play = play_frequency(*regrets);
            let strategy = [1.0 - play, play];
            let values = values(class);
            let node_value = strategy[0] * values[0] + strategy[1] * values[1];
            for action in 0..2 {
                let factor = discount.regret_factor(regrets[action]);
                regrets[action] = regrets[action] * factor + values[action] - node_value;
                sums[action] = sums[action] * discount.strategy + strategy[action];
            }
        }
    }
}

/// 양수 값에 비례하는 빈도 중 폴드가 아닌 행동의 것. 양수가 없으면 절반이다.
fn play_frequency(values: [f64; 2]) -> f64 {
    let [fold, play] = values.map(|value| value.max(0.0));
    if fold + play > 0.0 {
        play / (fold + play)
    } else {
        0.5
    }
}
