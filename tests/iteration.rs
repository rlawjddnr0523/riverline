//! 프리플랍과 플랍 풀이를 번갈아 하는 되풀이의 테스트.
//!
//! 플랍 풀이는 몇 분씩 걸리므로 레인지에 따라 바뀌는 가짜 가치로 바꿔 끼운다.

use std::fs;
use std::path::{Path, PathBuf};

use gto_solver::{
    Card, ClassPairValue, ClassValues, Combo, FlopBatch, FlopEntry, FlopList, FlopResult,
    FlopSolver, FlopStoreError, FlopValueError, FlopValueTable, FlopValues, HandClass,
    IterationConfig, IterationError, IterationEvent, IterationReport, Player, PreflopActions,
    PreflopGame, PreflopStrategy, Range, RepresentativeFlop, SpotConfig, all_in_matchup,
    average_ev_change, iterate, iteration_work, parse_cards, representative_flops, solve,
    solve_flop,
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
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn flops(list: &[(&str, f64)]) -> Vec<RepresentativeFlop> {
    list.iter()
        .map(|&(cards, weight)| RepresentativeFlop {
            cards: parse_cards(cards).unwrap().try_into().unwrap(),
            weight,
        })
        .collect()
}

/// 플랍 상황 넷 × 플랍 둘로 한 바퀴에 8번, 확인에 12번 푼다. 거친 바퀴는 없다.
fn config() -> IterationConfig {
    IterationConfig {
        starting_stack: 25.0,
        flops: flops(&[("Ks7d2c", 0.6), ("9h9d4c", 0.4)]),
        check_flops: flops(&[("AsTd3c", 0.5), ("8h7h5c", 0.3), ("QdQc6s", 0.2)]),
        rough_rounds: 0,
        ..IterationConfig::default()
    }
}

/// 두 클래스의, 보드와도 서로도 겹치지 않는 콤보 쌍의 수.
fn pairs(board: &[Card]) -> Vec<u32> {
    let live = |class: HandClass| -> Vec<Combo> {
        let combos = class.combos();
        combos
            .filter(|combo| !combo.cards().iter().any(|card| board.contains(card)))
            .collect()
    };
    let combos: Vec<_> = HandClass::all().map(live).collect();
    let mut pairs = Vec::with_capacity(CLASSES * CLASSES);
    for a in &combos {
        for b in &combos {
            let apart = |a: &Combo, b: &Combo| !a.cards().iter().any(|c| b.cards().contains(c));
            let count = a.iter().flat_map(|a| b.iter().filter(move |b| apart(a, b)));
            pairs.push(count.count() as u32);
        }
    }
    pairs
}

/// 승률로 나눈 팟에, 플랍과 두 레인지의 넓이에 따라 조금씩 다른 보정값을 넣은 가짜 풀이.
fn fake(spot: &SpotConfig) -> FlopResult {
    let width = |range: &Range| {
        let weights = range.iter().map(|(_, weight)| f64::from(weight));
        weights.sum::<f64>() / Combo::COUNT as f64
    };
    let board: f64 = spot.board.iter().map(|card| f64::from(card.rank())).sum();
    let factor = 0.8 + 0.002 * board + 0.1 * width(&spot.ip_range) - 0.05 * width(&spot.oop_range);
    let pairs = pairs(&spot.board);
    let values = ClassValues::from_fn(
        Player::Ip,
        spot.starting_pot,
        spot.effective_stack,
        |ip, oop| {
            let pairs = pairs[ip.index() * CLASSES + oop.index()];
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
    config: &IterationConfig,
    folder: &Path,
    limit: usize,
) -> (Result<IterationReport, IterationError>, usize) {
    let mut solved = 0;
    let report = iterate(
        config,
        folder,
        |spot| {
            if solved == limit {
                return Err(FlopValueError::InvalidMinWeight(-1.0));
            }
            solved += 1;
            Ok(fake(spot))
        },
        |_| {},
    );
    (report, solved)
}

/// 걸린 시간을 빼고 비트까지 같은지 본다.
#[track_caller]
fn assert_same(a: &IterationReport, b: &IterationReport) {
    assert_eq!(a.rough_rounds, b.rough_rounds);
    assert_eq!(a.rounds, b.rounds);
    assert_eq!(a.converged, b.converged);
    assert_eq!(a.solution.iterations, b.solution.iterations);
    assert!(a.solution.strategy == b.solution.strategy);
    assert!(a.solution.values == b.solution.values);
    assert!(a.flop_values == b.flop_values);
    assert!(a.check == b.check);
}

#[test]
fn a_run_cut_anywhere_ends_the_same() {
    let config = config();
    let whole = Folder::new("whole");
    let (expected, total) = run(&config, &whole.0, usize::MAX);
    let expected = expected.unwrap();
    assert!(expected.converged);
    assert!(expected.check.is_some());
    let rounds = expected.rounds.len();
    assert!(rounds >= 2, "레인지가 바뀌는 바퀴가 있어야 한다");
    assert_eq!(total, rounds * 8 + 12);

    // 첫 바퀴의 가운데, 바퀴 사이, 다음 바퀴의 가운데, 되풀이와 확인 사이, 확인의 가운데.
    let cuts = [3, 8, 11, rounds * 8, rounds * 8 + 5];
    let folder = Folder::new("cut");
    let mut done = 0;
    for cut in cuts {
        let (stopped, solved) = run(&config, &folder.0, cut - done);
        assert!(matches!(stopped, Err(IterationError::Flop(_))));
        done += solved;
        assert_eq!(done, cut);
    }
    let (resumed, solved) = run(&config, &folder.0, usize::MAX);
    assert_eq!(done + solved, total, "저장한 플랍을 다시 풀었다");
    assert_same(&resumed.unwrap(), &expected);

    // 모두 저장돼 있으면 하나도 풀지 않는다.
    let (again, solved) = run(&config, &folder.0, 0);
    assert_eq!(solved, 0);
    assert_same(&again.unwrap(), &expected);
}

/// 저장된 파일 전체.
fn files(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(files(&path));
        } else {
            found.push(path);
        }
    }
    found
}

#[test]
fn results_for_another_spot_are_refused() {
    let folder = Folder::new("different");
    let _ = run(&config(), &folder.0, 8);
    let changes: [fn(&mut IterationConfig); 7] = [
        |config| config.min_weight = 0.0001,
        |config| config.flop_target = 0.0015,
        |config| config.flop_target_bb = 0.001,
        |config| config.flop_max_iterations = 100,
        |config| config.starting_stack = 20.0,
        // 레인지만 달라진다.
        |config| config.oop_factor = 0.9,
        // 같은 스팟이라도 푼 방법이 다르면 답이 조금 다르다.
        |config| config.flop_solver = FlopSolver::Gpu,
    ];
    for change in changes {
        let mut other = config();
        change(&mut other);
        let (report, solved) = run(&other, &folder.0, usize::MAX);
        assert!(matches!(
            report,
            Err(IterationError::Store(FlopStoreError::DifferentSpot(_)))
        ));
        assert_eq!(solved, 0);
    }
    // 스레드 수는 결과를 바꾸지 않는다.
    let threads = IterationConfig {
        threads: 3,
        ..config()
    };
    let (_, solved) = run(&threads, &folder.0, 0);
    assert_eq!(solved, 0);
}

#[test]
fn damaged_files_are_refused_and_unfinished_ones_ignored() {
    let folder = Folder::new("damaged");
    let _ = run(&config(), &folder.0, 8);
    let saved = files(&folder.0);
    assert_eq!(saved.len(), 8);
    let whole = fs::read(&saved[0]).unwrap();
    let mut flipped = whole.clone();
    flipped[whole.len() / 2] ^= 1;
    for damaged in [&flipped[..], &whole[..whole.len() - 1], &whole[..40], b""] {
        fs::write(&saved[0], damaged).unwrap();
        let (report, _) = run(&config(), &folder.0, 0);
        match report {
            Err(IterationError::Store(FlopStoreError::Damaged(path))) => {
                assert_eq!(path, saved[0]);
            }
            other => panic!("{other:?}"),
        }
    }
    // 쓰다가 멈춘 파일만 남아 있으면 그 플랍을 다시 푼다.
    fs::rename(&saved[0], saved[0].with_extension("tmp")).unwrap();
    let (_, solved) = run(&config(), &folder.0, 1);
    assert_eq!(solved, 1);
    assert_eq!(fs::read(&saved[0]).unwrap(), whole);
}

#[test]
fn stopping_without_settling_is_reported() {
    let folder = Folder::new("unsettled");
    let config = IterationConfig {
        max_rounds: 2,
        max_ev_change: 0.0,
        ..config()
    };
    let (report, solved) = run(&config, &folder.0, usize::MAX);
    let report = report.unwrap();
    assert!(!report.converged);
    assert!(report.check.is_none());
    assert_eq!(report.rounds.len(), 2);
    assert_eq!(solved, 16);
    assert_eq!(report.rounds[0].flops.seconds, 8.0 * 1.5);
}

#[test]
fn rounds_share_the_average_of_their_flop_values() {
    // 바퀴마다 SB가 팟의 30%, 60%, 90%를 가져가는 가짜 풀이.
    let game = PreflopGame::new(25.0, &PreflopActions::default()).unwrap();
    let folder = Folder::new("average");
    let run = |max_rounds| {
        let config = IterationConfig {
            max_rounds,
            max_ev_change: 0.0,
            ..config()
        };
        let mut solved = 8 * files_in(&folder.0);
        iterate(
            &config,
            &folder.0,
            |spot| {
                let share = 0.3 * f64::from(solved as u32 / 8 + 1);
                solved += 1;
                let result = fake(spot);
                let values = ClassValues::from_fn(
                    Player::Ip,
                    spot.starting_pot,
                    spot.effective_stack,
                    |ip, oop| {
                        let cell = result.values.get(ip, oop);
                        ClassPairValue {
                            ev: cell.ev.map(|_| share * spot.starting_pot),
                            ..cell
                        }
                    },
                );
                Ok(FlopResult { values, ..result })
            },
            |_| {},
        )
        .unwrap()
    };
    let (aa, kk) = ("AA".parse().unwrap(), "KK".parse().unwrap());
    let mut before: Option<IterationReport> = None;
    for (rounds, average) in [(1, 0.3), (2, 0.45), (3, 0.6)] {
        let report = run(rounds);
        for start in game.flops() {
            let table = report.flop_values.get(start.entry).unwrap();
            assert!((table.sb_value(aa, kk) - average * start.pot).abs() < 1e-12);
        }
        // 앞 바퀴의 전략이 잃는 양은 평균이 아니라 새 가치표에서 잰다.
        if let Some(before) = before {
            let mut new = FlopValues::new();
            for start in game.flops() {
                let value = 0.3 * f64::from(rounds) * start.pot;
                new.insert(start.entry, FlopValueTable::from_fn(|_, _| value));
            }
            let lost = game.evaluate(&new, &before.solution.strategy).unwrap();
            let expected = (lost.sb_best_response_ev + lost.bb_best_response_ev) / 2.0;
            let round = report.rounds.last().unwrap();
            assert!((round.self_loss_bb - expected).abs() < 1e-9);
            assert!(expected > 0.0);
        }
        before = Some(report);
    }
}

/// 저장된 바퀴의 수.
fn files_in(folder: &Path) -> usize {
    fs::read_dir(folder).map_or(0, Iterator::count)
}

#[test]
fn rough_rounds_come_first_with_looser_targets() {
    let config = IterationConfig {
        rough_rounds: 2,
        rough_factor: 8.0,
        max_rounds: 3,
        ..config()
    };
    let folder = Folder::new("rough");
    let mut targets = Vec::new();
    let mut batches = Vec::new();
    let report = iterate(
        &config,
        &folder.0,
        |spot| {
            targets.push((spot.starting_pot, spot.target_exploitability));
            Ok(fake(spot))
        },
        |event| {
            if let IterationEvent::RoundDone(round) = event {
                batches.push(round.batch);
            }
        },
    )
    .unwrap();
    let done = report.rounds.len();
    let expected = (1..=2)
        .map(FlopBatch::Rough)
        .chain((1..=done as u32).map(FlopBatch::Round));
    assert!(batches.into_iter().eq(expected));
    assert_eq!(report.rough_rounds.len(), 2);
    // 확인은 정밀하게 푼다.
    let precise = |pot: f64| (0.01 / pot).min(0.005);
    let (rough, rest) = targets.split_at(2 * 8);
    assert!(
        rough
            .iter()
            .all(|&(pot, target)| target == 8.0 * precise(pot))
    );
    assert!(rest.iter().all(|&(pot, target)| target == precise(pot)));
    assert_eq!(rest.len(), done * 8 + 12);

    // 이어서 해도 같다.
    let (again, solved) = run(&config, &folder.0, 0);
    assert_eq!(solved, 0);
    assert_same(&again.unwrap(), &report);

    // 가치표는 거친 바퀴까지 고르게 평균하므로, 정밀한 바퀴만 네 번 돈 것과 똑같이 진행한다.
    let precise_only = IterationConfig {
        rough_rounds: 0,
        max_rounds: 2 + done as u32,
        max_ev_change: 0.0,
        check_flops: Vec::new(),
        ..config.clone()
    };
    let other = Folder::new("precise");
    let same = run(&precise_only, &other.0, usize::MAX).0.unwrap();
    assert!(same.flop_values == report.flop_values);
}

/// 거친 바퀴에서는 멈추지 않고, 정밀한 바퀴는 적어도 두 번 돈다.
#[test]
fn rough_rounds_do_not_settle_the_iteration() {
    let folder = Folder::new("loose");
    let config = IterationConfig {
        rough_rounds: 3,
        max_ev_change: 1000.0,
        ..config()
    };
    let report = run(&config, &folder.0, usize::MAX).0.unwrap();
    assert!(report.converged);
    assert_eq!((report.rough_rounds.len(), report.rounds.len()), (3, 2));
    let once = IterationConfig {
        max_rounds: 1,
        ..config
    };
    assert!(!run(&once, &folder.0, usize::MAX).0.unwrap().converged);
}

#[test]
fn events_count_down_the_remaining_work() {
    let folder = Folder::new("events");
    let config = IterationConfig {
        max_rounds: 1,
        ..config()
    };
    let _ = run(&config, &folder.0, 3);
    let mut sizes = Vec::new();
    let mut loaded_count = 0;
    let mut left = 0;
    let mut rounds = 0;
    iterate(
        &config,
        &folder.0,
        |spot| Ok(fake(spot)),
        |event| match event {
            IterationEvent::FlopDone {
                done,
                total,
                loaded,
                memory_bytes,
                remaining,
                ..
            } => {
                sizes.push(memory_bytes);
                assert_eq!((done, total), (sizes.len(), 8));
                loaded_count += usize::from(loaded);
                let now: u64 = remaining.iter().map(|&(_, bytes)| bytes).sum();
                assert!(done == 1 || now + memory_bytes == left);
                left = now;
            }
            IterationEvent::RoundDone(round) => {
                assert_eq!(round.batch, FlopBatch::Round(1));
                rounds += 1;
            }
        },
    )
    .unwrap();
    assert_eq!((loaded_count, left, rounds), (3, 0, 1));
    assert!(
        sizes.is_sorted_by(|a, b| a >= b),
        "큰 것부터 푼다: {sizes:?}"
    );
}

#[test]
fn rare_flops_and_missed_targets_are_reported() {
    // 승률로 어림하면 10bb에서 SB가 2bb로 올리는 일이 드물고, BB가 6bb로 다시 올리는 일은 없다.
    let folder = Folder::new("rare");
    let config = IterationConfig {
        starting_stack: 10.0,
        max_rounds: 1,
        ..config()
    };
    let report = iterate(
        &config,
        &folder.0,
        |spot| {
            let missed = spot.starting_pot == 2.0 && spot.board[0].rank() == 11;
            Ok(FlopResult {
                exploitability: if missed { 0.02 } else { 0.0001 },
                ..fake(spot)
            })
        },
        |_| {},
    )
    .unwrap();
    let flops = &report.rounds[0].flops;
    let rare: Vec<&str> = flops.rare.iter().map(|rare| rare.path.as_str()).collect();
    assert_eq!(rare, ["raise2bb/raise6bb/call"]);
    let missed: Vec<_> = flops
        .missed
        .iter()
        .map(|missed| (missed.path.as_str(), missed.flop.cards[0].to_string()))
        .collect();
    assert_eq!(missed, [("limp/check", "Ks".to_string())]);
}

/// 모든 클래스가 같은 빈도이고, 적지 않은 결정에서는 첫 행동만 하는 전략.
fn strategy(game: &PreflopGame, chosen: &[(&str, &[f64])]) -> PreflopStrategy {
    let frequencies = game.decisions().iter().map(|decision| {
        let first = |action: usize| if action == 0 { 1.0 } else { 0.0 };
        let found = chosen.iter().find(|(path, _)| *path == decision.path);
        (0..decision.actions.len())
            .map(|action| [found.map_or(first(action), |(_, f)| f[action]); CLASSES])
            .collect()
    });
    PreflopStrategy {
        frequencies: frequencies.collect(),
    }
}

fn flat(limp_check: f64) -> FlopValues {
    let mut values = FlopValues::new();
    for entry in FlopEntry::ALL {
        let value = if entry == FlopEntry::LimpCheck {
            limp_check
        } else {
            1.0
        };
        values.insert(entry, FlopValueTable::from_fn(|_, _| value));
    }
    values
}

#[test]
fn the_ev_change_matches_a_hand_calculation() {
    let game = PreflopGame::new(25.0, &PreflopActions::default()).unwrap();
    let change = |before: &[(&str, &[f64])], after: &[(&str, &[f64])]| {
        let before = game.evaluate(&flat(1.0), &strategy(&game, before)).unwrap();
        let after = game.evaluate(&flat(1.36), &strategy(&game, after)).unwrap();
        average_ev_change(&before, &after)
    };
    // SB는 언제나 림프하고 BB는 언제나 체크한다. 림프-체크의 가치가 0.36bb 오르면 SB의 네 행동 중
    // 림프의 EV만 0.36, BB의 세 행동 중 체크의 EV만 -0.36 바뀐다. 두 결정 모두 언제나 온다.
    let limp: &[(&str, &[f64])] = &[("", &[0.0, 1.0, 0.0, 0.0])];
    let expected = (0.36 / 4.0 + 0.36 / 3.0) / 2.0;
    assert!((change(limp, limp) - expected).abs() < 1e-12);
    // 절반만 림프하면 BB의 결정은 절반의 무게다. 무게는 바뀐 뒤의 전략으로 잰다.
    let half: &[(&str, &[f64])] = &[("", &[0.5, 0.5, 0.0, 0.0])];
    let expected = (0.36 / 4.0 + 0.5 * 0.36 / 3.0) / 1.5;
    assert!((change(limp, half) - expected).abs() < 1e-12);
}

/// 가치표가 조금 흔들리면 전략도 조금만 바뀐다. 균형을 그대로 구하면 같은 흔들림에도 EV가 비슷한 행동
/// 사이에서 전략이 뒤집혀, 가치표가 바뀐 것보다 EV가 훨씬 많이 바뀐다.
#[test]
fn a_small_change_in_flop_values_moves_the_evs_a_little() {
    let config = IterationConfig::default();
    for stack in [10.0, 15.0, 25.0, 40.0] {
        let game = PreflopGame::new(stack, &config.actions).unwrap();
        let values = game.equity_flop_values(config.oop_factor).unwrap();
        // 클래스 쌍마다 -0.01~0.01bb.
        let mut shaken = FlopValues::new();
        for entry in FlopEntry::ALL {
            let table = values.get(entry).unwrap();
            let noise = |sb: HandClass, bb: HandClass| {
                ((sb.index() * 31 + bb.index() * 17) % 201) as f64 / 10_000.0 - 0.01
            };
            let shake = |sb, bb| table.sb_value(sb, bb) + noise(sb, bb);
            shaken.insert(entry, FlopValueTable::from_fn(shake));
        }
        let solve = |values| game.solve_smoothed(values, config.temperature).unwrap();
        let change = average_ev_change(&solve(&values).values, &solve(&shaken).values);
        assert!(change < config.max_ev_change / 2.0, "{stack}bb {change}");
    }
}

#[test]
fn the_check_measures_the_strategy_on_the_other_flops() {
    let folder = Folder::new("check");
    let config = config();
    let report = run(&config, &folder.0, usize::MAX).0.unwrap();
    let check = report.check.unwrap();
    let game = PreflopGame::new(25.0, &config.actions).unwrap();
    let mut values = FlopValues::new();
    for (start, reach) in game.flops().iter().zip(&report.solution.values.flops) {
        let solved: Vec<_> = config
            .check_flops
            .iter()
            .map(|flop| {
                let spot =
                    gto_solver::flop_value_spot(start, &reach.sb, &reach.bb, flop.cards, 0.00001);
                (flop.weight, fake(&spot.unwrap()).values)
            })
            .collect();
        values.insert(start.entry, FlopValueTable::from_flops(&solved).unwrap());
    }
    let expected = game.evaluate(&values, &report.solution.strategy).unwrap();
    assert!(check.values == expected);
    let lost = (expected.sb_best_response_ev + expected.bb_best_response_ev) / 2.0;
    assert!((check.loss_bb - lost).abs() < 1e-12);
    assert!(lost > 0.0);
}

#[test]
fn the_work_lists_every_flop_and_its_target() {
    let work = iteration_work(&config()).unwrap();
    let found: Vec<_> = work
        .iter()
        .map(|work| (work.flop.path.as_str(), work.target))
        .collect();
    assert_eq!(
        found,
        [
            ("limp/check", 0.005),
            ("limp/raise3bb/call", 0.01 / 6.0),
            ("raise2bb/call", 0.0025),
            ("raise2bb/raise6bb/call", 0.01 / 12.0),
        ]
    );
    for work in &work {
        assert!(work.largest_bytes < work.round_bytes);
        assert!(work.largest_bytes < work.check_bytes);
    }
}

/// 하나라도 빠지면 플랍을 다 푼 다음에야 가치표를 만들지 못한다.
#[test]
fn the_representative_flops_cover_every_pair_of_classes() {
    for list in [FlopList::Thirty, FlopList::Hundred] {
        let mut total = vec![0; CLASSES * CLASSES];
        for flop in representative_flops(list) {
            for (total, count) in total.iter_mut().zip(pairs(&flop.cards)) {
                *total += count;
            }
        }
        assert!(total.iter().all(|&total| total > 0));
    }
}

#[test]
fn wrong_settings_are_refused() {
    let folder = Folder::new("settings");
    let refused = |change: fn(&mut IterationConfig)| {
        let mut config = config();
        change(&mut config);
        run(&config, &folder.0, 0).0.unwrap_err()
    };
    assert!(matches!(
        refused(|c| c.flops.clear()),
        IterationError::NoFlops
    ));
    assert!(matches!(
        refused(|c| c.max_rounds = 0),
        IterationError::ZeroMaxRounds
    ));
    for change in [(|c| c.flop_target = 0.0) as fn(&mut IterationConfig), |c| {
        c.flop_target_bb = f64::NAN
    }] {
        assert!(matches!(
            refused(change),
            IterationError::InvalidFlopTarget(_)
        ));
    }
    assert!(matches!(
        refused(|c| c.rough_factor = 0.5),
        IterationError::InvalidRoughFactor(_)
    ));
    assert!(matches!(
        refused(|c| c.max_ev_change = -1.0),
        IterationError::InvalidMaxEvChange(_)
    ));
    assert!(matches!(
        refused(|c| c.starting_stack = 0.0),
        IterationError::Preflop(_)
    ));
    assert!(!folder.0.exists());
}

#[test]
fn a_solved_flop_carries_the_class_values_of_the_ip() {
    let spot = SpotConfig {
        board: parse_cards("Ks7d2c9hJd").unwrap(),
        oop_range: "AA,KJo,76s".parse().unwrap(),
        ip_range: "QQ,AKs,A5o".parse().unwrap(),
        starting_pot: 4.0,
        effective_stack: 8.0,
        ..SpotConfig::default()
    };
    let result = solve_flop(&spot).unwrap();
    let solution = solve(&spot).unwrap();
    assert!(result.values == solution.class_values(Player::Ip));
    assert_eq!(result.exploitability, solution.exploitability());
    assert_eq!(result.iterations, solution.iterations());
    assert!(result.seconds > 0.0);
}
