//! 프리플랍 풀이와 대표 플랍 풀이를 번갈아 하는 되풀이([ADR 0004]).
//!
//! 1. 승률로 어림한 가치표로 프리플랍을 푼다. 답은 언제나 다듬은 전략
//!    ([`PreflopGame::solve_smoothed`])으로 구한다. 균형을 그대로 구하면 가치표가 조금만 바뀌어도
//!    전략이 뒤집혀, 가치표가 자리를 잡은 뒤에도 바퀴마다 EV가 흔들린다.
//! 2. 나온 레인지로 대표 플랍을 풀어 가치표를 새로 만들고, 지금까지의 바퀴에서 만든 가치표를 평균한
//!    것으로 프리플랍을 다시 푼다. 이것이 한 바퀴다. 새 가치표만 쓰면 두 레인지가 바퀴마다 서로에게
//!    반응하며 오가고 멈추지 않는다.
//! 3. 처음 몇 바퀴는 플랍을 거칠게 푼다. 승률로 어림한 가치표는 실제와 많이 달라 첫 바퀴들의 레인지는
//!    어차피 크게 바뀌므로, 정밀하게 풀 까닭이 없다.
//! 4. 정밀한 바퀴에서 앞의 프리플랍과 비교한 [평균 EV 변화](average_ev_change)가 기준 이하이면 멈춘다.
//! 5. 멈췄으면 마지막 레인지로 더 많은 플랍을 한 번 풀어, 구한 전략이 그 가치표에서 얼마나
//!    잃는지 잰다.
//!
//! 이 방법이 수렴한다는 보장은 없다. 정한 바퀴 안에 멈추지 않으면 멈추지 않았다고 알리고 끝낸다.
//!
//! 플랍 하나를 풀 때마다 저장하고, 같은 폴더로 다시 부르면 이어서 한다. 저장된 것을 읽어도 나머지
//! 계산은 처음부터 똑같이 하므로 결과는 한 번에 한 것과 같다.
//!
//! [ADR 0004]: ../docs/adr/0004-postflop-value-for-preflop.md

use std::fmt;
use std::path::Path;
use std::time::Instant;

use crate::flop_store::{self, FlopResult, FlopStoreError};
use crate::flop_values::{DEFAULT_MIN_WEIGHT, FlopValueError, flop_value_spot};
use crate::hand_class::HandClass;
use crate::preflop::{
    DecisionValues, FlopEntry, FlopReach, FlopValueTable, FlopValues, PreflopActions, PreflopError,
    PreflopFlop, PreflopGame, PreflopSolution, PreflopValues,
};
use crate::push_fold::STARTING_POT;
use crate::representative_flops::{FlopList, RepresentativeFlop, representative_flops};
use crate::solution::{Solution, estimate, solve};
use crate::spot::{Player, SpotConfig};

/// 대표 플랍을 무엇으로 푸는지. 답이 조금씩 달라, 저장한 결과를 서로 이어 쓰지 않는다.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum FlopSolver {
    /// [`solve_flop`].
    #[default]
    Cpu,
    /// `solve_flop_on_gpu`. 리버를 그래픽카드에서 32비트로 계산한다.
    Gpu,
}

/// 되풀이의 조건.
#[derive(Clone, PartialEq, Debug)]
pub struct IterationConfig {
    /// 두 플레이어의 시작 스택(bb).
    pub starting_stack: f64,
    pub actions: PreflopActions,
    /// 첫 가치표를 승률로 어림할 때의 보정값.
    pub oop_factor: f64,
    /// 프리플랍 전략을 다듬는 정도(bb).
    /// [`PreflopGame::solve_smoothed`]의 `temperature`다.
    pub temperature: f64,
    /// 바퀴마다 푸는 플랍.
    pub flops: Vec<RepresentativeFlop>,
    /// 멈춘 뒤 한 번만 푸는 플랍. 비어 있으면 풀지 않는다.
    pub check_flops: Vec<RepresentativeFlop>,
    /// 레인지에 없는 핸드의 가중치.
    pub min_weight: f64,
    /// 플랍 풀이의 목표 exploitability. 시작 팟 대비 비율이다.
    pub flop_target: f64,
    /// 플랍 풀이의 목표 exploitability를 bb로 정한 한도. `flop_target`과 이것 중 더 작은 쪽까지
    /// 푼다. 팟이 클수록 같은 비율이 더 많은 bb이기 때문이다.
    pub flop_target_bb: f64,
    pub flop_max_iterations: u32,
    /// 정밀한 바퀴에 앞서 플랍을 거칠게 푸는 바퀴의 수.
    pub rough_rounds: u32,
    /// 거친 바퀴에서 목표 exploitability에 곱하는 수. 1 이상이다.
    pub rough_factor: f64,
    /// 정밀한 바퀴의 평균 EV 변화(bb)가 이 값 이하이면 멈춘다. 거친 바퀴를 돌았으면 정밀한 바퀴를
    /// 적어도 두 번 돈다. 첫 번째에는 가치표의 대부분이 아직 거칠게 구한 것이기 때문이다.
    pub max_ev_change: f64,
    /// 정밀한 바퀴를 이만큼 돌아도 멈추지 않으면 그만둔다.
    pub max_rounds: u32,
    /// 플랍 풀이에 쓸 스레드 수. 0이면 논리 코어 수만큼 쓴다. 결과와는 상관없다.
    pub threads: usize,
    /// [`iterate`]에 넣는 플랍 풀이가 무엇인지. 저장하는 결과에 함께 적는다.
    pub flop_solver: FlopSolver,
}

/// `docs/plan.md`와 ADR 0004에서 정한 조건이다. 시작 스택은 비어 있어 직접 넣어야 한다.
impl Default for IterationConfig {
    fn default() -> IterationConfig {
        IterationConfig {
            starting_stack: 0.0,
            actions: PreflopActions::default(),
            oop_factor: PreflopGame::DEFAULT_OOP_FACTOR,
            temperature: 0.015,
            flops: representative_flops(FlopList::Thirty).to_vec(),
            check_flops: representative_flops(FlopList::Hundred).to_vec(),
            min_weight: DEFAULT_MIN_WEIGHT,
            flop_target: 0.005,
            flop_target_bb: 0.01,
            flop_max_iterations: 10_000,
            rough_rounds: 4,
            rough_factor: 8.0,
            max_ev_change: 0.01,
            max_rounds: 5,
            threads: 0,
            flop_solver: FlopSolver::Cpu,
        }
    }
}

/// 한 가지 레인지로 플랍들을 한 번 푸는 단위.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FlopBatch {
    /// 플랍을 거칠게 푸는 바퀴. 1부터 센다.
    Rough(u32),
    /// 플랍을 정밀하게 푸는 바퀴. 1부터 센다.
    Round(u32),
    /// 멈춘 뒤 [`IterationConfig::check_flops`]로 확인한다.
    Check,
}

impl fmt::Display for FlopBatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FlopBatch::Rough(round) => write!(f, "rough-{round}"),
            FlopBatch::Round(round) => write!(f, "round-{round}"),
            FlopBatch::Check => f.write_str("check"),
        }
    }
}

/// 되풀이 중에 일어난 일.
#[derive(Clone, PartialEq, Debug)]
pub enum IterationEvent<'a> {
    /// 플랍 하나를 풀었거나 저장된 것을 읽었다.
    FlopDone {
        batch: FlopBatch,
        /// 이 묶음에서 끝낸 수와 전체 수.
        done: usize,
        total: usize,
        path: &'a str,
        flop: &'a RepresentativeFlop,
        /// 저장된 것을 읽었는지.
        loaded: bool,
        exploitability: f64,
        iterations: u32,
        seconds: f64,
        /// 이 스팟의 예상 메모리(바이트). 목표가 같은 스팟끼리는 걸리는 시간이 여기에 거의
        /// 비례한다.
        memory_bytes: u64,
        /// 이 묶음에서 남은 스팟들의 예상 메모리의 합을 `path`마다 적은 것.
        remaining: &'a [(&'a str, u64)],
    },
    RoundDone(&'a RoundReport),
}

/// 레인지의 모든 핸드가 최소 가중치 이하라, 실제로는 거의 오지 않는 플랍. 가치는 그 플레이어가 모든
/// 핸드를 고르게 들었다고 보고 구한 것이다.
#[derive(Clone, PartialEq, Debug)]
pub struct RareFlop {
    pub path: String,
    /// 핸드 하나에서 이 플랍에 이를 확률.
    pub reach: f64,
}

/// 최대 반복 횟수에 걸려 목표까지 풀지 못한 플랍.
#[derive(Clone, PartialEq, Debug)]
pub struct MissedFlop {
    pub path: String,
    pub flop: RepresentativeFlop,
    pub target: f64,
    pub exploitability: f64,
}

/// 플랍들을 한 번 푼 기록.
#[derive(Clone, PartialEq, Debug)]
pub struct FlopBatchReport {
    /// 플랍 풀이에 걸린 시간의 합(초). 전에 풀어 저장한 것도 그때 걸린 시간으로 넣는다.
    pub seconds: f64,
    pub rare: Vec<RareFlop>,
    pub missed: Vec<MissedFlop>,
}

/// 한 바퀴의 기록.
#[derive(Clone, PartialEq, Debug)]
pub struct RoundReport {
    pub batch: FlopBatch,
    pub flops: FlopBatchReport,
    /// 앞의 프리플랍에서 바뀐 평균 EV(bb).
    pub ev_change: f64,
    /// 앞의 프리플랍 전략을, 그 레인지로 새로 만든 가치표에서 쓸 때 상대가 가치표 안에서 완벽히
    /// 공략하면 한 판에 평균 잃는 양(bb). 가치표를 평균하면 평균 EV 변화는 바퀴가 늘수록 저절로
    /// 작아지지만 이 값은 그렇지 않아, 정말 안정됐는지 볼 수 있다.
    pub self_loss_bb: f64,
    pub sb_average_ev: f64,
    /// 이 바퀴까지 평균한 가치표를 고정한 게임에서의 값. 시작 팟 대비 비율이다.
    pub exploitability: f64,
    /// 플랍마다 핸드 하나에서 이를 확률. 순서는 [`PreflopGame::flops`]와 같다.
    pub flop_reaches: Vec<f64>,
}

/// 더 많은 플랍으로 확인한 결과.
#[derive(Clone, PartialEq, Debug)]
pub struct CheckReport {
    pub flops: FlopBatchReport,
    /// 구한 전략을 이 플랍들의 가치표에서 쓸 때, 상대가 가치표 안에서 완벽히 공략하면 한 판에
    /// 평균 잃는 양(bb). 두 자리의 평균이다.
    pub loss_bb: f64,
    pub values: PreflopValues,
}

/// 되풀이의 결과.
#[derive(Clone, PartialEq, Debug)]
pub struct IterationReport {
    pub rough_rounds: Vec<RoundReport>,
    /// 정밀한 바퀴.
    pub rounds: Vec<RoundReport>,
    /// 정밀한 바퀴의 평균 EV 변화가 정한 바퀴 안에 기준 이하가 됐는지.
    pub converged: bool,
    /// 마지막 바퀴의 프리플랍.
    pub solution: PreflopSolution,
    /// 거친 바퀴까지 모든 바퀴의 가치표를 평균한 것. 마지막 프리플랍은 이것으로 풀었다.
    pub flop_values: FlopValues,
    /// 멈추지 않았거나 확인할 플랍이 없으면 `None`이다.
    pub check: Option<CheckReport>,
}

/// 되풀이가 실패한 이유.
#[derive(Debug)]
pub enum IterationError {
    Preflop(PreflopError),
    Flop(FlopValueError),
    Store(FlopStoreError),
    /// 풀 플랍이 없다.
    NoFlops,
    ZeroMaxRounds,
    InvalidFlopTarget(f64),
    InvalidRoughFactor(f64),
    InvalidMaxEvChange(f64),
    /// 플랍을 풀지 말지 정하는 비율이 0~1이 아니다.
    InvalidShare(f64),
}

impl fmt::Display for IterationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IterationError::Preflop(error) => error.fmt(f),
            IterationError::Flop(error) => error.fmt(f),
            IterationError::Store(error) => error.fmt(f),
            IterationError::NoFlops => f.write_str("풀 플랍이 없습니다"),
            IterationError::ZeroMaxRounds => f.write_str("최대 바퀴 수는 1 이상이어야 합니다"),
            IterationError::InvalidFlopTarget(value) => write!(
                f,
                "플랍 풀이의 목표 exploitability는 0보다 커야 합니다: {value}"
            ),
            IterationError::InvalidRoughFactor(value) => {
                write!(f, "거친 바퀴의 배수는 1 이상이어야 합니다: {value}")
            }
            IterationError::InvalidMaxEvChange(value) => {
                write!(f, "멈추는 평균 EV 변화는 0 이상이어야 합니다: {value}")
            }
            IterationError::InvalidShare(value) => write!(
                f,
                "드문 플랍의 확률과 레인지가 움직인 몫은 0~1이어야 합니다: {value}"
            ),
        }
    }
}

impl std::error::Error for IterationError {}

impl From<PreflopError> for IterationError {
    fn from(error: PreflopError) -> IterationError {
        IterationError::Preflop(error)
    }
}

impl From<FlopValueError> for IterationError {
    fn from(error: FlopValueError) -> IterationError {
        IterationError::Flop(error)
    }
}

impl From<FlopStoreError> for IterationError {
    fn from(error: FlopStoreError) -> IterationError {
        IterationError::Store(error)
    }
}

/// `before`에서 `after`로 바뀐 평균 EV(bb). 같은 게임의 두 값이어야 한다.
///
/// 결정 `d`에서 클래스 `c`를 들었을 때 행동별 EV가 바뀐 크기를 행동들에 고르게 평균하고, `after`에서
/// 그 클래스를 들고 그 결정에 이를 확률로 가중해 평균한다.
///
/// ```text
/// Σ_d Σ_c 도달(d, c) · 평균_a |EV_after(d, c, a) - EV_before(d, c, a)| / Σ_d Σ_c 도달(d, c)
/// ```
///
/// 거의 하지 않는 행동도 똑같이 센다. 그 행동의 EV가 아직 흔들리면 다음 바퀴에 고르는 행동이 바뀔 수
/// 있기 때문이다. 어느 한쪽에서 EV를 알 수 없는 클래스는 뺀다.
pub fn average_ev_change(before: &PreflopValues, after: &PreflopValues) -> f64 {
    decisions_ev_change(before.decisions.iter().zip(&after.decisions))
}

/// [`average_ev_change`]를 사람 수와 상관없이, 결정마다의 앞뒤 값으로 구한 것.
pub(crate) fn decisions_ev_change<'a>(
    decisions: impl Iterator<Item = (&'a DecisionValues, &'a DecisionValues)>,
) -> f64 {
    let (mut sum, mut total) = (0.0, 0.0);
    for (before, after) in decisions {
        for class in 0..HandClass::COUNT {
            let changes: Option<f64> = before
                .action_evs
                .iter()
                .zip(&after.action_evs)
                .map(|(before, after)| Some((after[class]? - before[class]?).abs()))
                .sum();
            if let Some(changes) = changes {
                let reach = after.class_reach[class];
                sum += reach * changes / after.action_evs.len() as f64;
                total += reach;
            }
        }
    }
    sum / total
}

/// 플랍 하나를 풀고 IP의 가치를 구한다.
pub fn solve_flop(spot: &SpotConfig) -> Result<FlopResult, FlopValueError> {
    let started = Instant::now();
    let solution = solve(spot).map_err(FlopValueError::Spot)?;
    Ok(flop_result(&solution, started))
}

/// [`solve_flop`]과 같지만 리버를 그래픽카드에서 계산한다. 가치는 다 푼 전략으로 CPU에서 구한다.
#[cfg(all(any(windows, target_os = "macos"), feature = "gpu"))]
pub fn solve_flop_on_gpu(spot: &SpotConfig) -> Result<FlopResult, FlopValueError> {
    use crate::gpu::{GpuError, Tuning, solve_on_gpu};

    let started = Instant::now();
    let solved = solve_on_gpu(spot, Tuning::default(), |_| {});
    let (solution, _) = solved.map_err(|error| match error {
        GpuError::Spot(error) => FlopValueError::Spot(error),
        error => FlopValueError::Gpu(error),
    })?;
    Ok(flop_result(&solution, started))
}

fn flop_result(solution: &Solution, started: Instant) -> FlopResult {
    FlopResult {
        values: solution.class_values(Player::Ip),
        exploitability: solution.exploitability(),
        iterations: solution.iterations(),
        seconds: started.elapsed().as_secs_f64(),
    }
}

/// 한 묶음에서 플랍에 이르는 길 하나를 푸는 일의 크기.
#[derive(Clone, PartialEq, Debug)]
pub struct IterationWork {
    pub flop: PreflopFlop,
    /// 정밀한 바퀴와 확인의 목표 exploitability. 시작 팟 대비 비율이다.
    pub target: f64,
    /// [`IterationConfig::flops`]를 한 번씩 풀 때의 예상 메모리의 합(바이트).
    pub round_bytes: u64,
    /// [`IterationConfig::check_flops`]를 한 번씩 풀 때의 합.
    pub check_bytes: u64,
    /// 가장 큰 스팟 하나.
    pub largest_bytes: u64,
}

/// 풀지 않고 일의 크기만 구한다. 순서는 [`PreflopGame::flops`]와 같다.
pub fn iteration_work(config: &IterationConfig) -> Result<Vec<IterationWork>, IterationError> {
    config.check()?;
    let game = PreflopGame::new(config.starting_stack, &config.actions)?;
    // 모든 콤보가 들어가므로 크기는 레인지와 상관없다.
    let all = [1.0; HandClass::COUNT];
    let work = |start: &PreflopFlop| -> Result<IterationWork, IterationError> {
        let mut largest_bytes = 0;
        let mut sum = |flops: &[RepresentativeFlop]| -> Result<u64, IterationError> {
            let mut sum = 0;
            for flop in flops {
                let spot = config.spot(FlopBatch::Check, start, &all, &all, flop)?;
                let bytes = memory_bytes(&spot)?;
                largest_bytes = bytes.max(largest_bytes);
                sum += bytes;
            }
            Ok(sum)
        };
        Ok(IterationWork {
            flop: start.clone(),
            target: config.target(start.pot),
            round_bytes: sum(&config.flops)?,
            check_bytes: sum(&config.check_flops)?,
            largest_bytes,
        })
    };
    game.flops().iter().map(work).collect()
}

fn memory_bytes(spot: &SpotConfig) -> Result<u64, FlopValueError> {
    let estimate = estimate(spot).map_err(FlopValueError::Spot)?;
    Ok(estimate.memory_bytes)
}

/// 되풀이한다. 플랍을 풀 때마다 `folder`에 저장하고, 이미 있는 것은 읽는다.
///
/// 플랍 풀이는 `solve_flop`에 맡긴다. 보통은 이 모듈의 [`solve_flop`]을 넣는다. 다른 것을 넣으면
/// [`IterationConfig::flop_solver`]도 맞춘다.
pub fn iterate(
    config: &IterationConfig,
    folder: &Path,
    mut solve_flop: impl FnMut(&SpotConfig) -> Result<FlopResult, FlopValueError>,
    mut observe: impl FnMut(IterationEvent),
) -> Result<IterationReport, IterationError> {
    config.check()?;
    let game = PreflopGame::new(config.starting_stack, &config.actions)?;
    let mut run = Run {
        config,
        game: &game,
        folder,
        solve_flop: &mut solve_flop,
        observe: &mut observe,
    };

    let mut flop_values = game.equity_flop_values(config.oop_factor)?;
    let mut solution = game.solve_smoothed(&flop_values, config.temperature)?;
    let mut rounds: Vec<RoundReport> = Vec::new();
    let mut converged = false;
    let rough = (1..=config.rough_rounds).map(FlopBatch::Rough);
    for batch in rough.chain((1..=config.max_rounds).map(FlopBatch::Round)) {
        let (new, flops) = run.solve_batch(batch, &config.flops, &solution)?;
        let self_loss_bb = loss_bb(&game.evaluate(&new, &solution.strategy)?);
        // 승률로 어림한 첫 가치표는 평균에 넣지 않는다.
        flop_values = if rounds.is_empty() {
            new
        } else {
            blend(&game, &flop_values, &new, 1.0 / (rounds.len() + 1) as f64)
        };
        let next = game.solve_smoothed(&flop_values, config.temperature)?;
        let ev_change = average_ev_change(&solution.values, &next.values);
        solution = next;
        let least = if config.rough_rounds == 0 { 1 } else { 2 };
        converged = matches!(batch, FlopBatch::Round(round) if round >= least)
            && ev_change <= config.max_ev_change;
        let report = RoundReport {
            batch,
            flops,
            ev_change,
            self_loss_bb,
            sb_average_ev: solution.values.sb_average_ev,
            exploitability: solution.values.exploitability,
            flop_reaches: solution
                .values
                .flops
                .iter()
                .map(|flop| flop.reach)
                .collect(),
        };
        (run.observe)(IterationEvent::RoundDone(&report));
        rounds.push(report);
        if converged {
            break;
        }
    }
    let precise = rounds.split_off(config.rough_rounds as usize);

    let check = if converged && !config.check_flops.is_empty() {
        let (values, flops) = run.solve_batch(FlopBatch::Check, &config.check_flops, &solution)?;
        let values = game.evaluate(&values, &solution.strategy)?;
        Some(CheckReport {
            flops,
            loss_bb: loss_bb(&values),
            values,
        })
    } else {
        None
    };
    Ok(IterationReport {
        rough_rounds: rounds,
        rounds: precise,
        converged,
        solution,
        flop_values,
        check,
    })
}

/// 상대가 완벽히 공략할 때 한 판에 평균 잃는 양(bb). 두 자리의 평균이다.
fn loss_bb(values: &PreflopValues) -> f64 {
    values.exploitability * STARTING_POT
}

/// 가치표마다 `new`를 `weight`, `old`를 나머지 비율로 섞는다.
fn blend(game: &PreflopGame, old: &FlopValues, new: &FlopValues, weight: f64) -> FlopValues {
    let mut blended = FlopValues::new();
    for start in game.flops() {
        let table = |values: &FlopValues| values.get(start.entry).cloned().expect("모두 채웠다");
        let (old, new) = (table(old), table(new));
        let value = |sb, bb| weight * new.sb_value(sb, bb) + (1.0 - weight) * old.sb_value(sb, bb);
        blended.insert(start.entry, FlopValueTable::from_fn(value));
    }
    blended
}

impl IterationConfig {
    pub(crate) fn check(&self) -> Result<(), IterationError> {
        if self.flops.is_empty() {
            return Err(IterationError::NoFlops);
        }
        if self.max_rounds == 0 {
            return Err(IterationError::ZeroMaxRounds);
        }
        for target in [self.flop_target, self.flop_target_bb] {
            if target.is_nan() || target <= 0.0 {
                return Err(IterationError::InvalidFlopTarget(target));
            }
        }
        if self.rough_factor.is_nan() || self.rough_factor < 1.0 {
            return Err(IterationError::InvalidRoughFactor(self.rough_factor));
        }
        if self.max_ev_change.is_nan() || self.max_ev_change < 0.0 {
            return Err(IterationError::InvalidMaxEvChange(self.max_ev_change));
        }
        Ok(())
    }

    /// 시작 팟이 `pot`인 플랍을 정밀하게 풀 때의 목표. 시작 팟 대비 비율이다.
    fn target(&self, pot: f64) -> f64 {
        self.flop_target.min(self.flop_target_bb / pot)
    }

    /// 스팟 `spot`에 `batch`의 목표와 멈추는 조건을 넣는다.
    pub(crate) fn finish_spot(&self, batch: FlopBatch, spot: SpotConfig) -> SpotConfig {
        let looser = match batch {
            FlopBatch::Rough(_) => self.rough_factor,
            FlopBatch::Round(_) | FlopBatch::Check => 1.0,
        };
        SpotConfig {
            target_exploitability: self.target(spot.starting_pot) * looser,
            max_iterations: self.flop_max_iterations,
            threads: self.threads,
            ..spot
        }
    }

    fn spot(
        &self,
        batch: FlopBatch,
        start: &PreflopFlop,
        sb: &[f64; HandClass::COUNT],
        bb: &[f64; HandClass::COUNT],
        flop: &RepresentativeFlop,
    ) -> Result<SpotConfig, FlopValueError> {
        let spot = flop_value_spot(start, sb, bb, flop.cards, self.min_weight)?;
        Ok(self.finish_spot(batch, spot))
    }
}

/// 플랍에 이르는 길 하나.
pub(crate) struct Place<'a> {
    pub path: &'a str,
    /// 저장하는 파일의 이름에 쓴다.
    pub name: String,
}

/// 풀 플랍 하나.
pub(crate) struct FlopJob<'a> {
    /// [`Place`]의 번호.
    pub place: usize,
    pub flop: &'a RepresentativeFlop,
    pub spot: SpotConfig,
    memory_bytes: u64,
}

impl<'a> FlopJob<'a> {
    pub fn new(
        place: usize,
        flop: &'a RepresentativeFlop,
        spot: SpotConfig,
    ) -> Result<FlopJob<'a>, FlopValueError> {
        let memory_bytes = memory_bytes(&spot)?;
        Ok(FlopJob {
            place,
            flop,
            spot,
            memory_bytes,
        })
    }
}

/// 묶음에서 플랍 하나를 끝낸 것.
pub(crate) struct FlopDone<'a> {
    done: usize,
    total: usize,
    path: &'a str,
    job: &'a FlopJob<'a>,
    loaded: bool,
    result: &'a FlopResult,
    remaining: &'a [(&'a str, u64)],
}

impl<'a> FlopDone<'a> {
    pub fn event(&self, batch: FlopBatch) -> IterationEvent<'a> {
        IterationEvent::FlopDone {
            batch,
            done: self.done,
            total: self.total,
            path: self.path,
            flop: self.job.flop,
            loaded: self.loaded,
            exploitability: self.result.exploitability,
            iterations: self.result.iterations,
            seconds: self.result.seconds,
            memory_bytes: self.job.memory_bytes,
            remaining: self.remaining,
        }
    }
}

type SolveFlop<'a> = dyn FnMut(&SpotConfig) -> Result<FlopResult, FlopValueError> + 'a;

/// `jobs`를 모두 풀거나 `folder`에서 읽는다. 결과의 순서는 `jobs`와 같다. `solver`는 `solve_flop`이 무엇인지다.
pub(crate) fn solve_jobs(
    jobs: &[FlopJob],
    places: &[Place],
    folder: &Path,
    solver: FlopSolver,
    solve_flop: &mut SolveFlop,
    observe: &mut dyn FnMut(FlopDone),
) -> Result<Vec<FlopResult>, IterationError> {
    // 메모리가 많이 드는 것부터 푼다. 모자라면 여러 시간 뒤가 아니라 처음에 드러난다.
    let mut order: Vec<usize> = (0..jobs.len()).collect();
    order.sort_by_key(|&job| std::cmp::Reverse(jobs[job].memory_bytes));
    let mut remaining: Vec<(&str, u64)> = places.iter().map(|place| (place.path, 0)).collect();
    for job in jobs {
        remaining[job.place].1 += job.memory_bytes;
    }
    let mut results: Vec<Option<FlopResult>> = vec![None; jobs.len()];
    for (done, index) in order.into_iter().enumerate() {
        let job = &jobs[index];
        let place = &places[job.place];
        let cards: String = job.flop.cards.iter().map(ToString::to_string).collect();
        let path = folder.join(format!("{}-{cards}.values", place.name));
        let saved = flop_store::load(&path, &job.spot, solver)?;
        let loaded = saved.is_some();
        let result = match saved {
            Some(result) => result,
            None => {
                let result = solve_flop(&job.spot)?;
                flop_store::save(&path, &job.spot, solver, &result)?;
                result
            }
        };
        remaining[job.place].1 -= job.memory_bytes;
        observe(FlopDone {
            done: done + 1,
            total: jobs.len(),
            path: place.path,
            job,
            loaded,
            result: &result,
            remaining: &remaining,
        });
        results[index] = Some(result);
    }
    let results = results.into_iter();
    Ok(results.map(|result| result.expect("모두 풀었다")).collect())
}

/// 최대 반복 횟수에 걸려 목표까지 풀지 못한 것.
pub(crate) fn missed(
    jobs: &[FlopJob],
    places: &[Place],
    results: &[FlopResult],
) -> Vec<MissedFlop> {
    jobs.iter()
        .zip(results)
        .filter(|(job, result)| result.exploitability > job.spot.target_exploitability)
        .map(|(job, result)| MissedFlop {
            path: places[job.place].path.to_string(),
            flop: *job.flop,
            target: job.spot.target_exploitability,
            exploitability: result.exploitability,
        })
        .collect()
}

/// 되풀이하는 동안 바뀌지 않는 것.
struct Run<'a> {
    config: &'a IterationConfig,
    game: &'a PreflopGame,
    folder: &'a Path,
    solve_flop: &'a mut SolveFlop<'a>,
    observe: &'a mut dyn FnMut(IterationEvent),
}

impl Run<'_> {
    /// `preflop`의 레인지로, 게임의 모든 플랍 상황에서 `list`를 풀어 가치표를 만든다.
    fn solve_batch(
        &mut self,
        batch: FlopBatch,
        list: &[RepresentativeFlop],
        preflop: &PreflopSolution,
    ) -> Result<(FlopValues, FlopBatchReport), IterationError> {
        let starts = self.game.flops();
        let reaches = &preflop.values.flops;
        let mut jobs = Vec::with_capacity(starts.len() * list.len());
        for (at, (start, reach)) in starts.iter().zip(reaches).enumerate() {
            for flop in list {
                let spot = self.config.spot(batch, start, &reach.sb, &reach.bb, flop)?;
                jobs.push(FlopJob::new(at, flop, spot)?);
            }
        }
        let places: Vec<Place> = starts
            .iter()
            .map(|start| Place {
                path: &start.path,
                name: name_of(start.entry).to_string(),
            })
            .collect();
        let folder = self.folder.join(batch.to_string());
        let results = solve_jobs(
            &jobs,
            &places,
            &folder,
            self.config.flop_solver,
            self.solve_flop,
            &mut |solved| (self.observe)(solved.event(batch)),
        )?;

        let mut report = FlopBatchReport {
            seconds: 0.0,
            rare: starts
                .iter()
                .zip(reaches)
                .filter_map(|(start, reach)| self.rare(start, reach))
                .collect(),
            missed: missed(&jobs, &places, &results),
        };
        // 모으는 순서는 푼 순서와 상관없이 목록의 순서다.
        let mut weighted: Vec<Vec<_>> = vec![Vec::new(); starts.len()];
        for (job, result) in jobs.iter().zip(results) {
            report.seconds += result.seconds;
            weighted[job.place].push((job.flop.weight, result.values));
        }
        let mut values = FlopValues::new();
        for (start, flops) in starts.iter().zip(&weighted) {
            values.insert(start.entry, FlopValueTable::from_flops(flops)?);
        }
        Ok((values, report))
    }

    fn rare(&self, start: &PreflopFlop, reach: &FlopReach) -> Option<RareFlop> {
        let below = |frequencies: &[f64]| {
            let min_weight = self.config.min_weight;
            frequencies.iter().all(|&frequency| frequency <= min_weight)
        };
        (below(&reach.sb) || below(&reach.bb)).then(|| RareFlop {
            path: start.path.clone(),
            reach: reach.reach,
        })
    }
}

/// 파일 이름에 쓰는 이름.
fn name_of(entry: FlopEntry) -> &'static str {
    match entry {
        FlopEntry::LimpCheck => "limp-check",
        FlopEntry::LimpRaiseCall => "limp-raise-call",
        FlopEntry::RaiseCall => "raise-call",
        FlopEntry::ThreeBetCall => "raise-raise-call",
    }
}
