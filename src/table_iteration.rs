//! 여러 명이 앉은 테이블의 프리플랍 풀이와 대표 플랍 풀이를 번갈아 하는 되풀이.
//!
//! 순서와 멈추는 기준은 두 명의 되풀이([`iterate`](crate::iterate))와 같다. 다른 것은 셋이다.
//!
//! - **드문 상황은 풀지 않는다.** 둘이 플랍을 보는 곳이 아홉 명이면 452가지인데 대부분은 거의 오지 않는다.
//!   [`min_flop_reach`](TableIterationConfig::min_flop_reach)보다 드문 곳은 승률 어림을 그대로 쓴다.
//!   바퀴마다 다시 세고, 한 번이라도 푼 곳은 그 뒤에 드물어져도 푼 값을 쓴다. 셋이 플랍을 보는 곳은 언제나
//!   승률로 어림한다.
//! - **레인지가 거의 그대로인 상황은 앞의 값을 다시 쓴다.** 두 레인지가 모두
//!   [`max_range_move`](TableIterationConfig::max_range_move)보다 덜 움직였을 때다.
//! - **판정은 자리마다 한다.** 셋부터는 상대가 공략해서 잃는 양이 하나로 정해지지 않으므로, 한 자리만 전략을
//!   바꿔 더 벌 수 있는 양을 잰다.
//!
//! 앞의 값을 다시 쓴 바퀴는 EV가 덜 바뀌는 것이 당연해서, 그것만 보고 멈추면 안 된다. 그래서 모두 새로 푼
//! 정밀한 바퀴가 기준을 한 번 통과한 다음의 정밀한 바퀴에서만 다시 쓴다. 거친 바퀴에서 푼 값은 정밀한 바퀴에
//! 물려주지 않고, 멈춘 뒤의 확인은 언제나 새로 푼다.

use std::path::Path;

use crate::flop_store::FlopResult;
use crate::flop_values::{FlopValueError, table_flop_spot};
use crate::hand_class::HandClass;
use crate::iteration::{
    FlopBatch, FlopJob, IterationConfig, IterationError, IterationEvent, MissedFlop, Place,
    decisions_ev_change, missed, solve_jobs,
};
use crate::preflop::FlopValueTable;
use crate::spot::SpotConfig;
use crate::table_game::{
    RivalOverlap, TableFlop, TableFlopReach, TableGame, TableModel, TableSolution, TableStart,
    TableValues, ThreeWayFavorite,
};
use crate::three_way::ThreeWayEquities;

/// 되풀이의 조건.
#[derive(Clone, PartialEq, Debug)]
pub struct TableIterationConfig {
    /// 앉은 사람 수. 2~9명이다.
    pub players: usize,
    /// 셋이 플랍을 볼 때의 보정값. [`TableModel::three_way_factor`]다.
    pub three_way_factor: f64,
    /// 셋이 플랍을 볼 때 승률을 그대로 쓰는 사람. [`TableModel::three_way_favorite`]다.
    pub three_way_favorite: ThreeWayFavorite,
    /// 셋이 앉았을 때만 고른다. [`TableModel::overlap`]이다.
    pub overlap: RivalOverlap,
    /// 처음에 어떤 전략에서 시작할지. 셋부터는 답이 하나라는 보장이 없어, 바꿔 풀어도 같은지 본다.
    pub start: TableStart,
    /// 핸드 하나에서 이를 확률이 이보다 작은 플랍은 풀지 않는다.
    pub min_flop_reach: f64,
    /// 앞서 풀 때보다 두 레인지가 모두 이보다 덜 움직였으면 다시 풀지 않는다. 레인지에서 차지하는 몫이
    /// 옮겨 간 비율(0~1)이고, 0이면 언제나 다시 푼다.
    pub max_range_move: f64,
    /// 두 명의 되풀이와 같은 조건.
    pub common: IterationConfig,
}

/// `docs/plan.md`에서 정한 조건이다. 사람 수와 시작 스택은 직접 넣어야 한다.
impl Default for TableIterationConfig {
    fn default() -> TableIterationConfig {
        let model = TableModel::default();
        TableIterationConfig {
            players: 0,
            three_way_factor: model.three_way_factor,
            three_way_favorite: model.three_way_favorite,
            overlap: model.overlap,
            start: TableStart::Fold,
            min_flop_reach: 0.001,
            max_range_move: 0.05,
            common: IterationConfig::default(),
        }
    }
}

/// 되풀이 중에 일어난 일.
#[derive(Clone, PartialEq, Debug)]
pub enum TableIterationEvent<'a> {
    /// 플랍을 풀지 않은 프리플랍 풀이가 끝났다. 바퀴를 시작하기 전이다.
    Started(&'a TableSolution),
    /// [`IterationEvent::FlopDone`]이다.
    Flop(IterationEvent<'a>),
    RoundDone(&'a TableRoundReport),
}

/// 한 바퀴의 기록. 자리의 순서는 [`TableGame::seats`], 플랍의 번호와 순서는 [`TableGame::flops`]다.
#[derive(Clone, PartialEq, Debug)]
pub struct TableRoundReport {
    pub batch: FlopBatch,
    /// 이번에 새로 푼 플랍.
    pub solved: Vec<usize>,
    /// 레인지가 거의 그대로라 앞의 값을 다시 쓴 플랍.
    pub reused: Vec<usize>,
    pub missed: Vec<MissedFlop>,
    /// 플랍 풀이에 걸린 시간의 합(초).
    pub seconds: f64,
    /// 앞의 프리플랍에서 바뀐 평균 EV(bb).
    pub ev_change: f64,
    /// 앞의 프리플랍 전략을, 그 레인지로 만든 가치표에서 쓸 때 자리마다 혼자 바꿔 더 버는 양(bb).
    pub previous_gains: Vec<f64>,
    /// 이 바퀴까지 평균한 가치표로 푼 프리플랍의 자리마다의 평균 손익.
    pub average_evs: Vec<f64>,
    pub deviation_gains: Vec<f64>,
    /// 플랍마다 핸드 하나에서 이를 확률.
    pub flop_reaches: Vec<f64>,
}

/// 더 많은 플랍으로 확인한 결과.
#[derive(Clone, PartialEq, Debug)]
pub struct TableCheckReport {
    pub solved: Vec<usize>,
    pub missed: Vec<MissedFlop>,
    pub seconds: f64,
    /// 구한 전략을 이 플랍들의 가치표에서 평가한 것.
    pub values: TableValues,
}

/// 되풀이의 결과.
#[derive(Clone, PartialEq, Debug)]
pub struct TableIterationReport {
    pub rough_rounds: Vec<TableRoundReport>,
    /// 정밀한 바퀴.
    pub rounds: Vec<TableRoundReport>,
    /// 정밀한 바퀴의 평균 EV 변화가 정한 바퀴 안에 기준 이하가 됐는지.
    pub converged: bool,
    /// 마지막 바퀴의 프리플랍.
    pub solution: TableSolution,
    /// 플랍마다 마지막 전략으로 이르는 정도.
    pub flop_reaches: Vec<TableFlopReach>,
    /// 플랍마다, 풀어 본 바퀴의 가치표를 평균한 것. 한 번도 풀지 않아 승률로 어림한 곳은 `None`이다.
    pub flop_values: Vec<Option<FlopValueTable>>,
    /// 멈추지 않았거나 확인할 플랍이 없으면 `None`이다.
    pub check: Option<TableCheckReport>,
}

impl TableIterationConfig {
    /// 되풀이하는 게임. 플랍 이후는 모두 승률로 어림한 채다. 둘이 앉으면 `equities`는 쓰지 않는다.
    pub fn game(&self, equities: &ThreeWayEquities) -> Result<TableGame, IterationError> {
        let IterationConfig {
            starting_stack,
            actions,
            oop_factor,
            ..
        } = &self.common;
        let game = if self.players == 2 {
            TableGame::two(*starting_stack, actions, *oop_factor)
        } else {
            let model = TableModel {
                oop_factor: *oop_factor,
                three_way_factor: self.three_way_factor,
                three_way_favorite: self.three_way_favorite,
                overlap: self.overlap,
            };
            TableGame::many(self.players, *starting_stack, actions, &model, equities)
        };
        Ok(game?)
    }
}

/// 되풀이한다. 플랍을 풀 때마다 `folder`에 저장하고, 이미 있는 것은 읽는다.
///
/// 플랍 풀이는 `solve_flop`에 맡긴다. 보통은 [`solve_flop`](crate::solve_flop)을 넣는다. 다른 것을 넣으면
/// [`IterationConfig::flop_solver`]도 맞춘다.
pub fn iterate_table(
    config: &TableIterationConfig,
    equities: &ThreeWayEquities,
    folder: &Path,
    mut solve_flop: impl FnMut(&SpotConfig) -> Result<FlopResult, FlopValueError>,
    mut observe: impl FnMut(TableIterationEvent),
) -> Result<TableIterationReport, IterationError> {
    let common = &config.common;
    common.check()?;
    for share in [config.min_flop_reach, config.max_range_move] {
        if !(0.0..=1.0).contains(&share) {
            return Err(IterationError::InvalidShare(share));
        }
    }
    let mut game = config.game(equities)?;
    let count = game.flops().len();

    let mut solution = game.solve_smoothed(&config.start, common.temperature)?;
    observe(TableIterationEvent::Started(&solution));
    let mut reaches = game.flop_reaches(&solution.strategy)?;
    let mut averages: Vec<Option<Average>> = vec![None; count];
    let mut last: Vec<Option<Solved>> = vec![None; count];
    let mut rounds: Vec<TableRoundReport> = Vec::new();
    // 모두 새로 푼 정밀한 바퀴가 기준을 통과했는지.
    let mut settled = false;
    let mut converged = false;
    let rough = (1..=common.rough_rounds).map(FlopBatch::Rough);
    for batch in rough.chain((1..=common.max_rounds).map(FlopBatch::Round)) {
        let precise = matches!(batch, FlopBatch::Round(_));
        let common_flops = (0..count).filter(|&flop| reaches[flop].reach >= config.min_flop_reach);
        let (reused, fresh): (Vec<usize>, Vec<usize>) = common_flops.partition(|&flop| {
            (settled || !precise)
                && last[flop].as_ref().is_some_and(|last| {
                    last.precise == precise
                        && last.reach.moved(&reaches[flop]) < config.max_range_move
                })
        });
        let batch_result = solve_batch(
            config,
            game.flops(),
            &reaches,
            batch,
            &fresh,
            folder,
            &mut solve_flop,
            &mut observe,
        )?;
        for (&flop, table) in fresh.iter().zip(batch_result.tables) {
            last[flop] = Some(Solved {
                reach: reaches[flop].clone(),
                table,
                precise,
            });
        }

        // 앞의 전략이 이번 레인지로 구한 값에서 얼마나 덜 맞는지 먼저 잰다.
        let now = || fresh.iter().chain(&reused).copied();
        let table_of = |flop: usize| {
            &last[flop]
                .as_ref()
                .expect("방금 풀었거나 앞서 풀었다")
                .table
        };
        for flop in now() {
            game.set_flop_values(flop, Some(table_of(flop)))?;
        }
        let previous_gains = game.evaluate(&solution.strategy)?.deviation_gains;
        for flop in now() {
            let average = match averages[flop].take() {
                None => Average {
                    table: table_of(flop).clone(),
                    rounds: 1,
                },
                Some(average) => average.with(table_of(flop)),
            };
            game.set_flop_values(flop, Some(&average.table))?;
            averages[flop] = Some(average);
        }

        let start = TableStart::Strategy(solution.strategy.clone());
        let next = game.solve_smoothed(&start, common.temperature)?;
        let (before, after) = (&solution.values.decisions, &next.values.decisions);
        let ev_change = decisions_ev_change(before.iter().zip(after));
        solution = next;
        reaches = game.flop_reaches(&solution.strategy)?;
        let passed = precise && ev_change <= common.max_ev_change;
        settled = passed && (settled || reused.is_empty());
        let least = if common.rough_rounds == 0 { 1 } else { 2 };
        converged = settled && matches!(batch, FlopBatch::Round(round) if round >= least);
        let report = TableRoundReport {
            batch,
            solved: fresh,
            reused,
            missed: batch_result.missed,
            seconds: batch_result.seconds,
            ev_change,
            previous_gains,
            average_evs: solution.values.average_evs.clone(),
            deviation_gains: solution.values.deviation_gains.clone(),
            flop_reaches: reaches.iter().map(|flop| flop.reach).collect(),
        };
        observe(TableIterationEvent::RoundDone(&report));
        rounds.push(report);
        if converged {
            break;
        }
    }
    let precise = rounds.split_off(common.rough_rounds as usize);

    let check = if converged && !common.check_flops.is_empty() {
        let solved: Vec<usize> = (0..count)
            .filter(|&flop| reaches[flop].reach >= config.min_flop_reach)
            .collect();
        let result = solve_batch(
            config,
            game.flops(),
            &reaches,
            FlopBatch::Check,
            &solved,
            folder,
            &mut solve_flop,
            &mut observe,
        )?;
        for (&flop, table) in solved.iter().zip(&result.tables) {
            game.set_flop_values(flop, Some(table))?;
        }
        Some(TableCheckReport {
            solved,
            missed: result.missed,
            seconds: result.seconds,
            values: game.evaluate(&solution.strategy)?,
        })
    } else {
        None
    };
    let tables = averages.into_iter();
    Ok(TableIterationReport {
        rough_rounds: rounds,
        rounds: precise,
        converged,
        solution,
        flop_reaches: reaches,
        flop_values: tables.map(|table| Some(table?.table)).collect(),
        check,
    })
}

/// 플랍 하나를 마지막으로 푼 것.
#[derive(Clone)]
struct Solved {
    /// 풀 때 쓴 레인지.
    reach: TableFlopReach,
    table: FlopValueTable,
    /// 정밀한 바퀴에서 풀었는지.
    precise: bool,
}

/// 바퀴마다의 가치표를 고르게 평균한 것.
#[derive(Clone)]
struct Average {
    table: FlopValueTable,
    rounds: u32,
}

impl Average {
    fn with(self, new: &FlopValueTable) -> Average {
        let rounds = self.rounds + 1;
        let weight = 1.0 / f64::from(rounds);
        let value = |ip, oop| {
            weight * new.sb_value(ip, oop) + (1.0 - weight) * self.table.sb_value(ip, oop)
        };
        Average {
            table: FlopValueTable::from_fn(value),
            rounds,
        }
    }
}

impl TableFlopReach {
    /// 두 레인지 가운데 더 많이 움직인 쪽에서, 레인지를 차지하는 몫이 옮겨 간 비율(0~1).
    fn moved(&self, other: &TableFlopReach) -> f64 {
        let share = |range: &[f64; HandClass::COUNT]| {
            let combos = HandClass::all().map(|class| class.combo_count() as f64);
            let weights: Vec<f64> = range.iter().zip(combos).map(|(r, n)| r * n).collect();
            let total: f64 = weights.iter().sum();
            weights.into_iter().map(move |weight| weight / total)
        };
        let moved = |a, b| {
            share(a)
                .zip(share(b))
                .map(|(a, b)| (a - b).abs())
                .sum::<f64>()
                / 2.0
        };
        moved(&self.ip, &other.ip).max(moved(&self.oop, &other.oop))
    }
}

/// 한 묶음을 푼 결과. 표의 순서는 받은 플랍의 순서다.
struct BatchResult {
    tables: Vec<FlopValueTable>,
    missed: Vec<MissedFlop>,
    seconds: f64,
}

/// `chosen`의 플랍마다 그 묶음의 대표 플랍을 모두 푼다.
#[expect(clippy::too_many_arguments, reason = "되풀이의 상태를 그대로 받는다")]
fn solve_batch(
    config: &TableIterationConfig,
    flops: &[TableFlop],
    reaches: &[TableFlopReach],
    batch: FlopBatch,
    chosen: &[usize],
    folder: &Path,
    solve_flop: &mut dyn FnMut(&SpotConfig) -> Result<FlopResult, FlopValueError>,
    observe: &mut dyn FnMut(TableIterationEvent),
) -> Result<BatchResult, IterationError> {
    let common = &config.common;
    let list = match batch {
        FlopBatch::Check => &common.check_flops,
        FlopBatch::Rough(_) | FlopBatch::Round(_) => &common.flops,
    };
    let mut jobs = Vec::with_capacity(chosen.len() * list.len());
    for (place, &flop) in chosen.iter().enumerate() {
        for card in list {
            let (start, reach) = (&flops[flop], &reaches[flop]);
            let spot = table_flop_spot(start, reach, card.cards, common.min_weight)?;
            jobs.push(FlopJob::new(place, card, common.finish_spot(batch, spot))?);
        }
    }
    let places: Vec<Place> = chosen
        .iter()
        .map(|&flop| Place {
            path: &flops[flop].path,
            name: file_name(&flops[flop]),
        })
        .collect();
    let folder = folder.join(batch.to_string());
    let results = solve_jobs(
        &jobs,
        &places,
        &folder,
        common.flop_solver,
        solve_flop,
        &mut |solved| observe(TableIterationEvent::Flop(solved.event(batch))),
    )?;

    let missed = missed(&jobs, &places, &results);
    let seconds = results.iter().map(|result| result.seconds).sum();
    let mut weighted: Vec<Vec<_>> = vec![Vec::new(); chosen.len()];
    for (job, result) in jobs.iter().zip(results) {
        weighted[job.place].push((job.flop.weight, result.values));
    }
    let tables = weighted
        .iter()
        .map(|flops| FlopValueTable::from_flops(flops));
    Ok(BatchResult {
        tables: tables.collect::<Result<_, _>>()?,
        missed,
        seconds,
    })
}

/// 액션 경로로 만든 파일 이름. 이어진 폴드는 수로 줄인다. 예: `fold6-raise2bb-fold-call`.
fn file_name(flop: &TableFlop) -> String {
    let actions: Vec<&str> = flop.path.split('/').collect();
    let runs = actions.chunk_by(|a, b| a == b && *a == "fold");
    let name = |run: &[&str]| match run.len() {
        1 => run[0].to_string(),
        count => format!("{}{count}", run[0]),
    };
    runs.map(name).collect::<Vec<_>>().join("-")
}
