//! 여러 명이 앉은 테이블에서 프리플랍과 플랍 풀이를 번갈아 하는 되풀이의 테스트.
//!
//! 플랍 풀이는 레인지에 따라 바뀌는 가짜 가치로 바꿔 끼운다.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use gto_solver::{
    ClassPairValue, ClassValues, Combo, FlopBatch, FlopResult, FlopSolver, FlopStoreError,
    FlopValueError, HandClass, IterationConfig, IterationError, IterationEvent, Player,
    PreflopActions, Range, RepresentativeFlop, RivalOverlap, SpotConfig, TableIterationConfig,
    TableIterationEvent, TableIterationReport, TableRoundReport, ThreeWayEquities, all_in_matchup,
    iterate, iterate_table, parse_cards,
};

const CLASSES: usize = HandClass::COUNT;

/// 테스트마다 따로 쓰고 끝나면 지우는 폴더.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let path = std::env::temp_dir().join(format!("riverline-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        Folder(path)
    }

    fn files(&self, batch: &str) -> Vec<String> {
        let entries = fs::read_dir(self.0.join(batch)).unwrap();
        let name = |entry: fs::DirEntry| entry.file_name().into_string().unwrap();
        let mut names: Vec<String> = entries.map(|entry| name(entry.unwrap())).collect();
        names.sort();
        names
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// 두 명의 승률을 곱해 어림한 세 명의 승률.
fn equities() -> &'static ThreeWayEquities {
    static EQUITIES: OnceLock<ThreeWayEquities> = OnceLock::new();
    EQUITIES.get_or_init(|| {
        let classes: Vec<HandClass> = HandClass::all().collect();
        let versus =
            |own: usize, rival: usize| all_in_matchup(classes[own], classes[rival]).equity();
        let mut bytes = Vec::new();
        for own in 0..CLASSES {
            for a in 0..CLASSES {
                for b in a..CLASSES {
                    let part = 1e6 * versus(own, a) * versus(own, b);
                    bytes.extend((part as u64 + 1).to_le_bytes());
                }
            }
        }
        ThreeWayEquities::from_bytes(&bytes).unwrap()
    })
}

fn flops(list: &[(&str, f64)]) -> Vec<RepresentativeFlop> {
    list.iter()
        .map(|&(cards, weight)| RepresentativeFlop {
            cards: parse_cards(cards).unwrap().try_into().unwrap(),
            weight,
        })
        .collect()
}

fn config(players: usize, rough_rounds: u32) -> TableIterationConfig {
    TableIterationConfig {
        players,
        // 겹침을 빼고 센 것보다 훨씬 빠르다. 넷부터는 언제나 이렇게 센다.
        overlap: RivalOverlap::Ignored,
        common: IterationConfig {
            starting_stack: 15.0,
            flops: flops(&[("Ks7d2c", 0.6), ("9h9d4c", 0.4)]),
            check_flops: flops(&[("AsTd3c", 0.5), ("8h7h5c", 0.5)]),
            rough_rounds,
            ..IterationConfig::default()
        },
        ..TableIterationConfig::default()
    }
}

/// 승률로 나눈 팟에, 두 레인지의 넓이에 따라 조금씩 다른 보정값을 넣은 가짜 풀이.
fn fake(spot: &SpotConfig) -> FlopResult {
    let width = |range: &Range| {
        let weights = range.iter().map(|(_, weight)| f64::from(weight));
        weights.sum::<f64>() / Combo::COUNT as f64
    };
    let board: f64 = spot.board.iter().map(|card| f64::from(card.rank())).sum();
    let factor = 0.8 + 0.002 * board + 0.1 * width(&spot.ip_range) - 0.05 * width(&spot.oop_range);
    let live = |class: HandClass| -> Vec<Combo> {
        let combos = class.combos();
        combos
            .filter(|combo| !combo.cards().iter().any(|card| spot.board.contains(card)))
            .collect()
    };
    let combos: Vec<Vec<Combo>> = HandClass::all().map(live).collect();
    let apart = |a: &Combo, b: &Combo| !a.cards().iter().any(|card| b.cards().contains(card));
    let pairs = |ip: HandClass, oop: HandClass| {
        let rivals = &combos[oop.index()];
        let count = |a| rivals.iter().filter(|b| apart(a, b)).count();
        combos[ip.index()].iter().map(count).sum::<usize>() as u32
    };
    let values = ClassValues::from_fn(
        Player::Ip,
        spot.starting_pot,
        spot.effective_stack,
        |ip, oop| {
            let pairs = pairs(ip, oop);
            let equity = all_in_matchup(ip, oop).equity();
            let share = equity / (equity + factor * (1.0 - equity));
            ClassPairValue {
                pairs,
                ev: (pairs > 0).then_some(share * spot.starting_pot),
            }
        },
    );
    FlopResult {
        values,
        exploitability: spot.target_exploitability * 0.9,
        iterations: 70,
        seconds: 1.5,
    }
}

/// 가짜 풀이로 되풀이한다. `limit`번 푼 다음에는 실패한다. 결과와 푼 횟수를 돌려준다.
fn run(
    config: &TableIterationConfig,
    folder: &Path,
    limit: usize,
) -> (Result<TableIterationReport, IterationError>, usize) {
    let mut solved = 0;
    let solve = |spot: &SpotConfig| {
        if solved == limit {
            return Err(FlopValueError::InvalidMinWeight(-1.0));
        }
        solved += 1;
        Ok(fake(spot))
    };
    let report = iterate_table(config, equities(), folder, solve, |_| {});
    (report, solved)
}

fn all_rounds(report: &TableIterationReport) -> impl Iterator<Item = &TableRoundReport> {
    report.rough_rounds.iter().chain(&report.rounds)
}

#[test]
fn two_seats_reach_the_same_answer_as_the_two_player_iteration() {
    let folders = [Folder::new("two-a"), Folder::new("two-b")];
    let config = TableIterationConfig {
        min_flop_reach: 0.0,
        max_range_move: 0.0,
        ..config(2, 1)
    };
    let expected = iterate(&config.common, &folders[0].0, |spot| Ok(fake(spot)), |_| {}).unwrap();
    let found = run(&config, &folders[1].0, usize::MAX).0.unwrap();
    assert!(expected.converged && found.converged);
    assert_eq!(found.rounds.len(), expected.rounds.len());
    let close = |a: f64, b: f64| assert!((a - b).abs() < 5e-4, "{a} {b}");
    for (found, expected) in
        all_rounds(&found).zip(expected.rough_rounds.iter().chain(&expected.rounds))
    {
        assert_eq!(found.batch, expected.batch);
        close(found.average_evs[0], expected.sb_average_ev);
        close(
            found.previous_gains.iter().sum::<f64>() / 2.0,
            expected.self_loss_bb,
        );
    }
    let (found, expected) = (found.check.unwrap(), expected.check.unwrap());
    close(
        found.values.deviation_gains.iter().sum::<f64>() / 2.0,
        expected.loss_bb,
    );
}

#[test]
fn an_interrupted_run_continues_to_the_same_result() {
    let config = config(3, 1);
    let folder = Folder::new("whole");
    let (whole, solved) = run(&config, &folder.0, usize::MAX);
    let whole = whole.unwrap();
    assert!(whole.converged);

    let parts = Folder::new("parts");
    let first = solved / 2;
    let (stopped, _) = run(&config, &parts.0, first);
    assert!(matches!(stopped, Err(IterationError::Flop(_))));
    let (rest, more) = run(&config, &parts.0, usize::MAX);
    let rest = rest.unwrap();
    assert_eq!(first + more, solved);
    assert_eq!(rest.rough_rounds, whole.rough_rounds);
    assert_eq!(rest.rounds, whole.rounds);
    assert!(rest.solution.strategy == whole.solution.strategy);
    assert!(rest.flop_values == whole.flop_values);
    assert!(rest.check == whole.check);

    // 바퀴마다 새로 푼 플랍만 파일로 남고, 이름이 겹치지 않는다.
    for round in all_rounds(&whole) {
        let name = round.batch.to_string();
        if round.solved.is_empty() {
            assert!(!folder.0.join(name).exists());
        } else {
            assert_eq!(folder.files(&name).len(), 2 * round.solved.len());
        }
    }
    let game = config.game(equities()).unwrap();
    let check = whole.check.unwrap();
    let paths: Vec<&str> = check
        .solved
        .iter()
        .map(|&flop| game.flops()[flop].path.as_str())
        .collect();
    assert!(paths.contains(&"raise2bb/fold/call"), "{paths:?}");
    let files = folder.files("check");
    assert!(
        files.contains(&"raise2bb-fold-call-AsTd3c.values".to_string()),
        "{files:?}"
    );
}

#[test]
fn flops_solved_another_way_are_refused() {
    let config = config(2, 0);
    let folder = Folder::new("solver");
    let _ = run(&config, &folder.0, 1);
    let mut other = config.clone();
    other.common.flop_solver = FlopSolver::Gpu;
    let (refused, solved) = run(&other, &folder.0, usize::MAX);
    assert!(matches!(
        refused,
        Err(IterationError::Store(FlopStoreError::DifferentSpot(_)))
    ));
    assert_eq!(solved, 0);
}

#[test]
fn rare_flops_keep_the_approximation() {
    let config = config(3, 1);
    let folder = Folder::new("rare");
    let report = run(&config, &folder.0, usize::MAX).0.unwrap();
    let mut before: Option<&TableRoundReport> = None;
    for round in all_rounds(&report) {
        if let Some(before) = before {
            let mut worked = [&round.solved[..], &round.reused].concat();
            worked.sort_unstable();
            let common: Vec<usize> = (0..before.flop_reaches.len())
                .filter(|&flop| before.flop_reaches[flop] >= config.min_flop_reach)
                .collect();
            assert_eq!(worked, common);
        }
        before = Some(round);
    }
    let ever: Vec<bool> = (0..report.flop_values.len())
        .map(|flop| all_rounds(&report).any(|round| round.solved.contains(&flop)))
        .collect();
    let filled: Vec<bool> = report.flop_values.iter().map(Option::is_some).collect();
    assert_eq!(ever, filled);
    assert!(filled.contains(&true) && filled.contains(&false));
}

#[test]
fn values_are_reused_only_after_a_fresh_precise_round_passes() {
    let config = TableIterationConfig {
        max_range_move: 1.0,
        ..config(3, 2)
    };
    let folder = Folder::new("reuse");
    let report = run(&config, &folder.0, usize::MAX).0.unwrap();
    assert!(report.converged);
    // 레인지가 얼마나 움직이든 다시 쓰므로, 거친 둘째 바퀴는 새로 오게 된 플랍만 푼다.
    let seen = &report.rough_rounds[0].solved;
    assert!(!report.rough_rounds[1].reused.is_empty());
    assert!(
        report.rough_rounds[1]
            .solved
            .iter()
            .all(|flop| !seen.contains(flop))
    );
    // 거친 값을 정밀한 바퀴에 물려주지 않는다.
    assert!(report.rounds[0].reused.is_empty());
    let mut passed = false;
    for round in &report.rounds {
        assert!(passed || round.reused.is_empty());
        passed = round.ev_change <= config.common.max_ev_change;
    }
    assert!(!report.rounds.last().unwrap().reused.is_empty());
    let check = report.check.unwrap();
    assert_eq!(folder.files("check").len(), 2 * check.solved.len());
}

#[test]
fn it_reports_the_start_every_flop_and_every_round() {
    let config = config(3, 1);
    let folder = Folder::new("events");
    let (mut started, mut solved, mut rounds) = (0, Vec::new(), Vec::new());
    let report = iterate_table(
        &config,
        equities(),
        &folder.0,
        |spot| Ok(fake(spot)),
        |event| match event {
            TableIterationEvent::Started(_) => started += 1,
            TableIterationEvent::Flop(IterationEvent::FlopDone {
                batch, done, total, ..
            }) => {
                solved.push((batch, done, total));
            }
            TableIterationEvent::Flop(event) => panic!("{event:?}"),
            TableIterationEvent::RoundDone(round) => rounds.push(round.clone()),
        },
    )
    .unwrap();
    assert_eq!(started, 1);
    assert_eq!(rounds, all_rounds(&report).cloned().collect::<Vec<_>>());
    let last = solved.last().unwrap();
    assert_eq!(last.0, FlopBatch::Check);
    assert_eq!(last.1, last.2);
}

#[test]
fn rejects_shares_outside_zero_to_one() {
    let folder = Folder::new("shares");
    for (min_flop_reach, max_range_move) in [(-0.1, 0.05), (0.001, 1.5), (f64::NAN, 0.05)] {
        let config = TableIterationConfig {
            min_flop_reach,
            max_range_move,
            ..config(3, 1)
        };
        let error = run(&config, &folder.0, 0).0.unwrap_err();
        assert!(matches!(error, IterationError::InvalidShare(_)), "{error}");
    }
}

#[test]
fn a_game_without_flops_has_nothing_to_solve() {
    let mut config = config(3, 1);
    config.common.actions = PreflopActions::all_in_or_fold();
    let folder = Folder::new("allin");
    let (report, solved) = run(&config, &folder.0, usize::MAX);
    let report = report.unwrap();
    assert_eq!(solved, 0);
    assert!(report.converged);
    assert!(
        report
            .solution
            .values
            .deviation_gains
            .iter()
            .all(|&gain| gain < 0.005)
    );
}
