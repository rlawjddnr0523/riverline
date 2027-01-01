//! `--preflop`의 실행과 JSON 변환.
//!
//! 옵션이 없으면 플랍 이후의 가치를 승률로 어림해 1초쯤에 푼다. `--solve-flops`를 주면 대표 플랍을
//! 풀어 가치를 고치는 되풀이를 하며, 여러 시간이 걸린다.

use std::collections::HashMap;
use std::error::Error;
use std::io::Write;
use std::path::Path;

use gto_solver::{
    CheckReport, FlopBatch, FlopBatchReport, FlopSolver, HandClass, IterationConfig,
    IterationEvent, IterationReport, PreflopActions, PreflopGame, PreflopSolution,
    PreflopSolveConfig, RoundReport, iterate, iteration_work, solve_flop,
};
use serde::Serialize;

const OOP_FACTOR: f64 = PreflopGame::DEFAULT_OOP_FACTOR;
const FLOP_VALUES_NOTE: &str = "플랍 이후의 가치는 플랍을 풀지 않고 승률로 어림한 값입니다. \
                                전략과 EV도 어림이며 최종 답이 아닙니다";
const SOLVED_NOTE: &str = "플랍 이후의 가치는 대표 플랍을 풀어 구한 값입니다";
const NOT_CONVERGED_NOTE: &str = "정한 바퀴 안에 평균 EV 변화가 기준 이하로 줄지 않았습니다. \
                                  전략과 EV는 최종 답이 아닙니다";
/// 예상 메모리 1GiB인 플랍을 기본 목표까지 푸는 데 걸리는 시간(초). MacBook Pro M3 Pro에서 40bb
/// 스팟 여섯 개를 재면 14~23초였고, 스택이 작을수록 빨라 10bb에서는 5~10초다(2026-12-24).
const SECONDS_PER_GIB: f64 = 16.0;
/// 그래픽카드로 풀 때의 값. RTX 5060 Ti에서 플랍 몇 개로 어림한 것이라, 전체를 돌리면 실제 시간으로
/// 고쳐야 한다.
const SECONDS_PER_GIB_ON_GPU: f64 = 4.0;
/// 거친 바퀴 하나의 시간. 정밀한 바퀴의 몇 배인지다. 40bb의 모노톤 플랍 두 개로 재면 0.37배였다
/// (2026-12-25).
const ROUGH_ROUND_SHARE: f64 = 0.4;

#[cfg(not(all(any(windows, target_os = "macos"), feature = "gpu")))]
const NO_GPU: &str = "--gpu를 쓰려면 Windows에서 --features gpu를 붙여 빌드해야 합니다";

/// `--preflop <스택>` 뒤의 옵션.
pub struct Options<'a> {
    pub stack: String,
    /// 되풀이하며 플랍 풀이를 저장할 폴더.
    pub folder: Option<&'a Path>,
    /// 풀지 않고 되풀이의 크기만 알린다.
    pub estimate: bool,
    /// 플랍 풀이의 목표 exploitability(시작 팟 대비 비율).
    pub flop_target: Option<String>,
    /// 되풀이하는 최대 바퀴 수. 합격 기준은 기본값인 다섯 번이다.
    pub max_rounds: Option<String>,
    /// 플랍의 리버를 그래픽카드에서 계산한다.
    pub gpu: bool,
}

pub fn run(options: &Options) -> Result<(), Box<dyn Error>> {
    if options.folder.is_none() && !options.estimate {
        return run_approximation(&options.stack);
    }
    let mut config = IterationConfig {
        starting_stack: parse_stack(&options.stack)?,
        flop_solver: if options.gpu {
            FlopSolver::Gpu
        } else {
            FlopSolver::Cpu
        },
        ..IterationConfig::default()
    };
    if let Some(target) = &options.flop_target {
        config.flop_target = target.parse().map_err(|_| {
            format!("플랍 풀이의 목표는 비율(0.005 = 0.5%)이어야 합니다: '{target}'")
        })?;
        // `solve`의 설정 파일과 같은 실수를 막는다.
        if config.flop_target >= 0.05 {
            return Err(format!(
                "플랍 풀이의 목표가 너무 큽니다. 0.5%는 0.005로 적습니다: {target}"
            )
            .into());
        }
    }
    if let Some(rounds) = &options.max_rounds {
        config.max_rounds = rounds
            .parse()
            .map_err(|_| format!("바퀴 수는 1 이상의 정수여야 합니다: '{rounds}'"))?;
    }
    match options.folder {
        Some(folder) if !options.estimate => run_iteration(&config, folder),
        _ => run_estimate(&config),
    }
}

fn parse_stack(stack: &str) -> Result<f64, String> {
    stack
        .parse()
        .map_err(|_| format!("시작 스택은 숫자(bb)여야 합니다: '{stack}'"))
}

fn gib(bytes: u64) -> f64 {
    bytes as f64 / (1u64 << 30) as f64
}

fn hours(seconds: f64) -> String {
    let minutes = (seconds / 60.0).ceil() as u64;
    match minutes / 60 {
        0 => format!("{minutes}분"),
        hours => format!("{hours}시간 {}분", minutes % 60),
    }
}

/// 되풀이가 풀 플랍의 크기와 어림한 시간을 알린다.
fn run_estimate(config: &IterationConfig) -> Result<(), Box<dyn Error>> {
    let work = iteration_work(config)?;
    let round: u64 = work.iter().map(|work| work.round_bytes).sum();
    let check: u64 = work.iter().map(|work| work.check_bytes).sum();
    let seconds_per_gib = match config.flop_solver {
        FlopSolver::Cpu => SECONDS_PER_GIB,
        FlopSolver::Gpu => SECONDS_PER_GIB_ON_GPU,
    };
    let seconds = |bytes| gib(bytes) * seconds_per_gib;
    crate::print_json(&EstimateJson {
        starting_stack: config.starting_stack,
        flops: work
            .iter()
            .map(|work| FlopWorkJson {
                path: work.flop.path.clone(),
                target_exploitability: work.target,
                round_gib: gib(work.round_bytes),
                check_gib: gib(work.check_bytes),
                largest_gib: gib(work.largest_bytes),
            })
            .collect(),
        rough_rounds: config.rough_rounds,
        max_rounds: config.max_rounds,
        rough_round_seconds: ROUGH_ROUND_SHARE * seconds(round),
        round_seconds: seconds(round),
        check_seconds: seconds(check),
        max_seconds: seconds(round)
            * (ROUGH_ROUND_SHARE * f64::from(config.rough_rounds) + f64::from(config.max_rounds))
            + seconds(check),
    })
}

fn run_iteration(config: &IterationConfig, folder: &Path) -> Result<(), Box<dyn Error>> {
    let solve = match config.flop_solver {
        FlopSolver::Cpu => solve_flop,
        #[cfg(all(any(windows, target_os = "macos"), feature = "gpu"))]
        FlopSolver::Gpu => gto_solver::solve_flop_on_gpu,
        #[cfg(not(all(any(windows, target_os = "macos"), feature = "gpu")))]
        FlopSolver::Gpu => return Err(NO_GPU.into()),
    };
    let mut progress = Progress::default();
    let report = iterate(config, folder, solve, |event| progress.show(event))?;
    let mut stderr = std::io::stderr();
    if !report.converged {
        let _ = writeln!(stderr, "주의: {NOT_CONVERGED_NOTE}");
    }
    if let Some(check) = &report.check {
        let _ = writeln!(
            stderr,
            "플랍 {}개로 확인: 한 판에 평균 {:.5}bb를 잃습니다",
            config.check_flops.len(),
            check.loss_bb
        );
    }
    let game = PreflopGame::new(config.starting_stack, &config.actions)?;
    crate::print_json(&PreflopJson::from_iteration(&game, config, &report))
}

/// 되풀이의 진행을 표준 오류에 한 줄씩 알린다.
#[derive(Default)]
struct Progress {
    /// 플랍에 이르는 길마다, 이번 실행에서 푼 스팟의 예상 메모리와 걸린 시간의 합.
    solved: HashMap<String, (u64, f64)>,
}

impl Progress {
    fn show(&mut self, event: IterationEvent) {
        let mut stderr = std::io::stderr();
        // 진행 표시를 쓰지 못해도 풀이는 계속한다.
        let _ = match event {
            IterationEvent::FlopDone {
                batch,
                done,
                total,
                path,
                flop,
                loaded,
                exploitability,
                iterations,
                seconds,
                memory_bytes,
                remaining,
            } => {
                let solved = self.solved.entry(path.to_string()).or_default();
                if !loaded {
                    solved.0 += memory_bytes;
                    solved.1 += seconds;
                }
                let cards: String = flop.cards.iter().map(ToString::to_string).collect();
                let step = step_name(batch);
                let source = if loaded { ", 저장된 것" } else { "" };
                writeln!(
                    stderr,
                    "{step} {done}/{total} {path} {cards}: {iterations}회 {:.4}% {seconds:.0}초{source}{}",
                    exploitability * 100.0,
                    self.remaining(remaining)
                )
            }
            IterationEvent::RoundDone(round) => writeln!(
                stderr,
                "{} 끝: 평균 EV 변화 {:.5}bb, 앞 전략이 잃는 양 {:.5}bb, SB 평균 손익 {:+.5}bb, 플랍 풀이 {}",
                step_name(round.batch),
                round.ev_change,
                round.self_loss_bb,
                round.sb_average_ev,
                hours(round.flops.seconds)
            ),
        };
    }

    /// 이 묶음에 남은 시간. 길마다 목표 정확도가 달라 속도도 따로 잰다. 아직 풀지 않은 길은 지금까지의
    /// 평균으로 본다.
    fn remaining(&self, remaining: &[(&str, u64)]) -> String {
        let rate = |(bytes, seconds): (u64, f64)| (bytes > 0).then_some(seconds / bytes as f64);
        let all = self
            .solved
            .values()
            .fold((0, 0.0), |sum, solved| (sum.0 + solved.0, sum.1 + solved.1));
        let Some(average) = rate(all) else {
            return String::new();
        };
        let seconds: f64 = remaining
            .iter()
            .map(|&(path, bytes)| {
                let own = self.solved.get(path).copied().and_then(rate);
                bytes as f64 * own.unwrap_or(average)
            })
            .sum();
        format!(", 남은 시간 약 {}", hours(seconds))
    }
}

fn step_name(batch: FlopBatch) -> String {
    match batch {
        FlopBatch::Rough(round) => format!("거친 {round}바퀴"),
        FlopBatch::Round(round) => format!("{round}바퀴"),
        FlopBatch::Check => "확인".to_string(),
    }
}

/// 시작 스택이 `stack`bb인 2인 프리플랍 게임을 푼다.
fn run_approximation(stack: &str) -> Result<(), Box<dyn Error>> {
    let starting_stack = parse_stack(stack)?;
    let game = PreflopGame::new(starting_stack, &PreflopActions::default())?;
    let flop_values = game.equity_flop_values(OOP_FACTOR)?;
    let solution = game.solve(&flop_values, &PreflopSolveConfig::default())?;
    let mut stderr = std::io::stderr();
    let _ = writeln!(
        stderr,
        "반복 {}: exploitability {:.6}% (시작 팟 대비)",
        solution.iterations,
        solution.values.exploitability * 100.0
    );
    let _ = writeln!(stderr, "주의: {FLOP_VALUES_NOTE}");
    let flop_values = FlopValuesJson::Approximation {
        method: "equity_approximation",
        oop_factor: OOP_FACTOR,
        note: FLOP_VALUES_NOTE,
    };
    crate::print_json(&PreflopJson::new(&game, &solution, flop_values))
}

/// EV는 모두 핸드를 시작할 때의 칩을 0으로 둔 손익(bb)이다.
#[derive(Serialize)]
struct PreflopJson {
    /// 두 플레이어의 시작 스택(bb).
    starting_stack: f64,
    flop_values: FlopValuesJson,
    /// 시작 팟(1.5bb) 대비 비율. `flop_values`를 고정한 게임에서의 값이다.
    exploitability: f64,
    iterations: u32,
    total_seconds: f64,
    /// 모든 핸드의 평균 손익.
    sb_average_ev: f64,
    bb_average_ev: f64,
    decisions: Vec<DecisionJson>,
    flops: Vec<FlopJson>,
}

/// 플랍 이후의 가치를 구한 방법.
#[derive(Serialize)]
#[serde(untagged)]
#[expect(
    clippy::large_enum_variant,
    reason = "실행마다 하나만 만들어 바로 출력한다"
)]
enum FlopValuesJson {
    Approximation {
        method: &'static str,
        oop_factor: f64,
        note: &'static str,
    },
    Solved {
        method: &'static str,
        note: &'static str,
        /// 플랍을 `cpu`로 풀었는지, 리버를 `gpu`에 맡겼는지.
        flop_solver: &'static str,
        /// 바퀴마다 푼 플랍의 수.
        flops: usize,
        min_weight: f64,
        /// 프리플랍 전략을 다듬는 정도(bb). 클수록 EV가 다른 행동도 섞는다.
        temperature: f64,
        /// 플랍 풀이의 목표. 시작 팟 대비 비율과 bb 중 더 작은 쪽까지 푼다.
        flop_target: f64,
        flop_target_bb: f64,
        /// 거친 바퀴에서는 플랍 풀이의 목표를 이만큼 곱해 느슨하게 한다.
        rough_factor: f64,
        /// 멈추는 평균 EV 변화(bb).
        max_ev_change: f64,
        /// 정밀한 바퀴의 최대 수.
        max_rounds: u32,
        /// 정한 바퀴 안에 멈췄는지.
        converged: bool,
        /// 정밀한 바퀴에 앞서 플랍을 거칠게 푼 바퀴.
        rough_rounds: Vec<RoundJson>,
        /// 정밀한 바퀴.
        rounds: Vec<RoundJson>,
        /// 더 많은 플랍으로 확인한 것. 멈추지 않았으면 `null`이다.
        check: Option<CheckJson>,
    },
}

#[derive(Serialize)]
struct RoundJson {
    round: usize,
    /// 앞의 프리플랍에서 바뀐 평균 EV(bb).
    ev_change: f64,
    /// 앞의 전략을 그 레인지로 새로 만든 가치표에서 쓸 때 한 판에 평균 잃는 양(bb).
    self_loss_bb: f64,
    sb_average_ev: f64,
    exploitability: f64,
    /// 순서는 `flops`와 같다.
    flop_reaches: Vec<f64>,
    flop_solves: BatchJson,
}

#[derive(Serialize)]
struct CheckJson {
    flops: usize,
    /// 상대가 완벽히 공략할 때 한 판에 평균 잃는 양(bb).
    loss_bb: f64,
    sb_average_ev: f64,
    sb_best_response_ev: f64,
    bb_best_response_ev: f64,
    flop_solves: BatchJson,
}

#[derive(Serialize)]
struct BatchJson {
    seconds: f64,
    /// 한쪽의 모든 핸드가 최소 가중치 이하인, 거의 오지 않는 플랍.
    rare: Vec<RareJson>,
    /// 최대 반복 횟수에 걸려 목표까지 풀지 못한 플랍.
    missed: Vec<MissedJson>,
}

#[derive(Serialize)]
struct RareJson {
    path: String,
    reach: f64,
}

#[derive(Serialize)]
struct MissedJson {
    path: String,
    flop: String,
    target: f64,
    exploitability: f64,
}

/// 되풀이의 크기. 시간은 M3 Pro에서, `--gpu`면 RTX 5060 Ti에서 잰 속도로 어림한 것이다.
#[derive(Serialize)]
struct EstimateJson {
    starting_stack: f64,
    flops: Vec<FlopWorkJson>,
    rough_rounds: u32,
    max_rounds: u32,
    rough_round_seconds: f64,
    round_seconds: f64,
    check_seconds: f64,
    /// 최대 바퀴를 모두 돌고 확인까지 할 때.
    max_seconds: f64,
}

#[derive(Serialize)]
struct FlopWorkJson {
    path: String,
    target_exploitability: f64,
    /// 한 바퀴에서 푸는 스팟들의 예상 메모리의 합.
    round_gib: f64,
    check_gib: f64,
    largest_gib: f64,
}

impl BatchJson {
    fn new(report: &FlopBatchReport) -> BatchJson {
        BatchJson {
            seconds: report.seconds,
            rare: report
                .rare
                .iter()
                .map(|rare| RareJson {
                    path: rare.path.clone(),
                    reach: rare.reach,
                })
                .collect(),
            missed: report
                .missed
                .iter()
                .map(|missed| MissedJson {
                    path: missed.path.clone(),
                    flop: missed.flop.cards.iter().map(ToString::to_string).collect(),
                    target: missed.target,
                    exploitability: missed.exploitability,
                })
                .collect(),
        }
    }
}

impl RoundJson {
    /// `round`는 1부터 센다.
    fn new(round: usize, report: &RoundReport) -> RoundJson {
        RoundJson {
            round,
            ev_change: report.ev_change,
            self_loss_bb: report.self_loss_bb,
            sb_average_ev: report.sb_average_ev,
            exploitability: report.exploitability,
            flop_reaches: report.flop_reaches.clone(),
            flop_solves: BatchJson::new(&report.flops),
        }
    }
}

impl CheckJson {
    fn new(flops: usize, report: &CheckReport) -> CheckJson {
        CheckJson {
            flops,
            loss_bb: report.loss_bb,
            sb_average_ev: report.values.sb_average_ev,
            sb_best_response_ev: report.values.sb_best_response_ev,
            bb_best_response_ev: report.values.bb_best_response_ev,
            flop_solves: BatchJson::new(&report.flops),
        }
    }
}

#[derive(Serialize)]
struct DecisionJson {
    /// 액션 경로. 첫 결정은 빈 문자열이다.
    path: String,
    player: String,
    /// 핸드 하나에서 이 결정에 이를 확률.
    reach: f64,
    actions: Vec<String>,
    /// `actions`와 같은 순서다. 이 결정에 이르렀을 때의 평균이다.
    average_frequencies: Vec<f64>,
    hand_classes: Vec<HandClassJson>,
}

#[derive(Serialize)]
struct HandClassJson {
    hand_class: String,
    /// 이 클래스를 받고 이 결정에 이를 확률. 모두 더하면 결정의 `reach`다.
    reach: f64,
    /// `actions`와 같은 순서다.
    frequencies: Vec<f64>,
    /// `actions`와 같은 순서다. 상대가 이 결정까지 오는 일이 없으면 `null`이다.
    action_evs: Vec<Option<f64>>,
}

#[derive(Serialize)]
struct FlopJson {
    path: String,
    pot: f64,
    effective_stack: f64,
    /// 핸드 하나에서 이 플랍에 이를 확률.
    reach: f64,
}

impl PreflopJson {
    fn from_iteration(
        game: &PreflopGame,
        config: &IterationConfig,
        report: &IterationReport,
    ) -> PreflopJson {
        let check = report.check.as_ref();
        let rounds = |reports: &[RoundReport]| {
            let numbered = (1..).zip(reports);
            numbered
                .map(|(round, report)| RoundJson::new(round, report))
                .collect()
        };
        let flop_values = FlopValuesJson::Solved {
            method: "representative_flops",
            note: if report.converged {
                SOLVED_NOTE
            } else {
                NOT_CONVERGED_NOTE
            },
            flop_solver: match config.flop_solver {
                FlopSolver::Cpu => "cpu",
                FlopSolver::Gpu => "gpu",
            },
            flops: config.flops.len(),
            min_weight: config.min_weight,
            flop_target: config.flop_target,
            flop_target_bb: config.flop_target_bb,
            rough_factor: config.rough_factor,
            temperature: config.temperature,
            max_ev_change: config.max_ev_change,
            max_rounds: config.max_rounds,
            converged: report.converged,
            rough_rounds: rounds(&report.rough_rounds),
            rounds: rounds(&report.rounds),
            check: check.map(|check| CheckJson::new(config.check_flops.len(), check)),
        };
        PreflopJson::new(game, &report.solution, flop_values)
    }

    fn new(
        game: &PreflopGame,
        solution: &PreflopSolution,
        flop_values: FlopValuesJson,
    ) -> PreflopJson {
        let values = &solution.values;
        let decisions = game
            .decisions()
            .iter()
            .zip(&values.decisions)
            .zip(&solution.strategy.frequencies)
            .map(|((decision, values), frequencies)| DecisionJson {
                path: decision.path.clone(),
                player: decision.player.to_string(),
                reach: values.reach,
                actions: decision.actions.iter().map(ToString::to_string).collect(),
                average_frequencies: values.average_frequencies.clone(),
                hand_classes: HandClass::all()
                    .map(|hand_class| {
                        let index = hand_class.index();
                        HandClassJson {
                            hand_class: hand_class.to_string(),
                            reach: values.class_reach[index],
                            frequencies: frequencies.iter().map(|action| action[index]).collect(),
                            action_evs: values.action_evs.iter().map(|evs| evs[index]).collect(),
                        }
                    })
                    .collect(),
            })
            .collect();
        let flops = game
            .flops()
            .iter()
            .zip(&values.flops)
            .map(|(flop, values)| FlopJson {
                path: flop.path.clone(),
                pot: flop.pot,
                effective_stack: flop.effective_stack,
                reach: values.reach,
            })
            .collect();
        PreflopJson {
            starting_stack: game.starting_stack(),
            flop_values,
            exploitability: values.exploitability,
            iterations: solution.iterations,
            total_seconds: solution.solve_time.as_secs_f64(),
            sb_average_ev: values.sb_average_ev,
            bb_average_ev: values.bb_average_ev,
            decisions,
            flops,
        }
    }
}

#[cfg(test)]
mod tests {
    use gto_solver::{
        ClassPairValue, ClassValues, FlopList, FlopResult, Player, all_in_matchup,
        representative_flops,
    };

    use super::*;

    /// 팟을 승률로 나누는 가짜 풀이로 되풀이한 결과의 JSON.
    fn json(name: &str) -> (IterationReport, serde_json::Value) {
        let config = IterationConfig {
            starting_stack: 10.0,
            flops: representative_flops(FlopList::Thirty)[..3].to_vec(),
            check_flops: representative_flops(FlopList::Hundred)[..4].to_vec(),
            rough_rounds: 1,
            max_rounds: 2,
            ..IterationConfig::default()
        };
        let name = format!("riverline-json-{name}-{}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        let mut progress = Progress::default();
        let report = iterate(
            &config,
            &folder,
            |spot| {
                let value = |ip, oop| ClassPairValue {
                    pairs: 1,
                    ev: Some(all_in_matchup(ip, oop).equity() * spot.starting_pot),
                };
                Ok(FlopResult {
                    values: ClassValues::from_fn(
                        Player::Ip,
                        spot.starting_pot,
                        spot.effective_stack,
                        value,
                    ),
                    // 팟 2bb인 림프-체크만 목표를 넘긴다.
                    exploitability: if spot.starting_pot == 2.0 { 0.02 } else { 0.0 },
                    iterations: 10,
                    seconds: 2.0,
                })
            },
            |event| progress.show(event),
        );
        let _ = std::fs::remove_dir_all(&folder);
        let report = report.unwrap();
        let game = PreflopGame::new(config.starting_stack, &config.actions).unwrap();
        let json = PreflopJson::from_iteration(&game, &config, &report);
        let json = serde_json::to_value(json).unwrap();
        (report, json)
    }

    #[test]
    fn the_iteration_is_recorded_with_its_rounds_and_check() {
        // 가짜 가치는 레인지와 상관없어 두 번째 바퀴부터 바뀌지 않지만, 거친 바퀴 뒤에는 정밀한
        // 바퀴를 두 번 돈다.
        let (report, json) = json("settled");
        assert!(report.converged);
        let values = &json["flop_values"];
        assert_eq!(values["method"], "representative_flops");
        assert_eq!(values["note"], SOLVED_NOTE);
        assert_eq!(values["converged"], true);
        assert_eq!(values["flops"], 3);
        let rough = values["rough_rounds"].as_array().unwrap();
        assert_eq!(rough.len(), 1);
        assert!(rough[0]["ev_change"].as_f64().unwrap() > 0.01);
        let rounds = values["rounds"].as_array().unwrap();
        assert_eq!(rounds.len(), 2);
        assert_eq!(
            (&rounds[0]["round"], &rounds[1]["round"]),
            (&1.into(), &2.into())
        );
        // 가치표의 끝자리가 달라져 프리플랍 풀이가 다른 걸음에서 멈추므로, 풀이의 허용 오차만큼은
        // 차이가 난다.
        for round in rounds {
            let change = round["ev_change"].as_f64().unwrap();
            assert!(change < 1e-4, "{change}");
        }
        assert_eq!(rounds[1]["self_loss_bb"], report.rounds[1].self_loss_bb);
        assert_eq!(rounds[1]["flop_solves"]["seconds"], 4.0 * 3.0 * 2.0);
        assert_eq!(rounds[1]["flop_reaches"].as_array().unwrap().len(), 4);
        let missed = &rounds[0]["flop_solves"]["missed"];
        let missed = missed.as_array().unwrap();
        assert_eq!(missed.len(), 3);
        assert!(missed.iter().all(|missed| missed["path"] == "limp/check"));
        let check = report.check.as_ref().unwrap();
        assert_eq!(values["check"]["flops"], 4);
        assert_eq!(values["check"]["loss_bb"], check.loss_bb);
        // 전략과 행동별 EV는 승률로 어림했을 때와 같은 자리에 있다.
        assert_eq!(json["sb_average_ev"], report.solution.values.sb_average_ev);
        assert_eq!(json["decisions"].as_array().unwrap().len(), 10);
        assert_eq!(json["flops"].as_array().unwrap().len(), 4);
    }

    #[test]
    fn an_unsettled_iteration_says_so() {
        let config = IterationConfig::default();
        let (mut report, _) = json("unsettled");
        report.converged = false;
        report.check = None;
        let game = PreflopGame::new(10.0, &config.actions).unwrap();
        let json = serde_json::to_value(PreflopJson::from_iteration(&game, &config, &report));
        let values = &json.unwrap()["flop_values"];
        assert_eq!(values["note"], NOT_CONVERGED_NOTE);
        assert_eq!(values["converged"], false);
        assert!(values["check"].is_null());
    }

    #[test]
    fn remaining_time_follows_the_speed_of_each_flop() {
        let mut progress = Progress::default();
        assert_eq!(progress.remaining(&[("limp/check", 600)]), "");
        progress.solved.insert("limp/check".into(), (100, 60.0));
        progress.solved.insert("raise2bb/call".into(), (100, 180.0));
        // 600 × 0.6초 + 아직 풀지 않은 길 100 × 평균 1.2초 = 8분.
        let left = progress.remaining(&[("limp/check", 600), ("limp/raise3bb/call", 100)]);
        assert_eq!(left, ", 남은 시간 약 8분");
        assert_eq!(hours(3.0 * 3600.0 + 61.0), "3시간 2분");
    }
}
