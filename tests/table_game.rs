//! 여러 명이 앉은 프리플랍 게임. 둘이 앉으면 2인 엔진과 같은 답이 나오는지로 확인한다.

use gto_solver::{
    FlopValueTable, FlopValues, HandClass, PreflopAction, PreflopActions, PreflopError,
    PreflopGame, PreflopSolveConfig, PreflopStrategy, RivalOverlap, Seat, TableDecision, TableGame,
    TableModel, TableSolution, TableSolveConfig, ThreeWayEquities, all_in_matchup,
};

const FACTOR: f64 = PreflopGame::DEFAULT_OOP_FACTOR;

/// 세 명의 승률표 대신 쓰는 것. 모든 셋이 팟을 똑같이 나눈다. 진짜 표는 만드는 데 오래 걸린다.
fn even_equities() -> ThreeWayEquities {
    let cells = HandClass::COUNT * HandClass::COUNT * (HandClass::COUNT + 1) / 2;
    let bytes: Vec<u8> = std::iter::repeat_n(1u64.to_le_bytes(), cells)
        .flatten()
        .collect();
    ThreeWayEquities::from_bytes(&bytes).unwrap()
}

fn three_seats(stack: f64, actions: &PreflopActions, overlap: RivalOverlap) -> TableGame {
    let model = TableModel {
        overlap,
        ..TableModel::default()
    };
    TableGame::many(3, stack, actions, &model, &even_equities()).unwrap()
}

fn iterations(count: u32) -> TableSolveConfig {
    TableSolveConfig {
        target_gain_bb: 0.0,
        max_iterations: count,
        ..TableSolveConfig::default()
    }
}

fn two_player_strategy(stack: f64, actions: &PreflopActions, count: u32) -> PreflopStrategy {
    let game = PreflopGame::new(stack, actions).unwrap();
    let config = PreflopSolveConfig {
        target_exploitability: 0.0,
        max_iterations: count,
    };
    let values = game.equity_flop_values(FACTOR).unwrap();
    game.solve(&values, &config).unwrap().strategy
}

/// 두 결정에서 빈도가 가장 다른 정도.
fn widest_gap(a: &[[f64; HandClass::COUNT]], b: &[[f64; HandClass::COUNT]]) -> f64 {
    assert_eq!(a.len(), b.len());
    a.iter()
        .flatten()
        .zip(b.iter().flatten())
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f64::max)
}

fn decision(game: &TableGame, path: &str) -> usize {
    game.decisions()
        .iter()
        .position(|decision| decision.path == path)
        .unwrap()
}

#[test]
fn two_seats_give_the_two_player_solution() {
    for (stack, actions) in [
        (15.0, PreflopActions::default()),
        (40.0, PreflopActions::default()),
        (10.0, PreflopActions::all_in_or_fold()),
    ] {
        let two = PreflopGame::new(stack, &actions).unwrap();
        let table = TableGame::two(stack, &actions, FACTOR).unwrap();
        let paths: Vec<_> = table.decisions().iter().map(|d| &d.path).collect();
        let expected: Vec<_> = two.decisions().iter().map(|d| &d.path).collect();
        assert_eq!(paths, expected);

        let solution = table.solve(&iterations(200)).unwrap();
        let strategy = two_player_strategy(stack, &actions, 200);
        for (path, (ours, theirs)) in paths.iter().zip(
            solution
                .strategy
                .frequencies
                .iter()
                .zip(&strategy.frequencies),
        ) {
            let gap = widest_gap(ours, theirs);
            assert!(gap < 1e-6, "{stack}bb {path}: {gap}");
        }

        // 손익, 도달 확률, 공략당하는 양도 2인 엔진이 같은 전략을 평가한 것과 같다.
        let values = two
            .evaluate(&two.equity_flop_values(FACTOR).unwrap(), &solution.strategy)
            .unwrap();
        let ours = &solution.values;
        assert!((ours.average_evs[0] - values.sb_average_ev).abs() < 1e-9);
        assert!(ours.average_evs.iter().sum::<f64>().abs() < 1e-9);
        let gains: f64 = ours.deviation_gains.iter().sum();
        assert!((gains / 2.0 - values.exploitability * 1.5).abs() < 1e-9);
        for (ours, theirs) in ours.decisions.iter().zip(&values.decisions) {
            assert!((ours.reach - theirs.reach).abs() < 1e-9);
            for (ours, theirs) in ours.action_evs.iter().zip(&theirs.action_evs) {
                for (ours, theirs) in ours.iter().zip(theirs) {
                    assert_eq!(ours.is_some(), theirs.is_some());
                    assert!((ours.unwrap_or(0.0) - theirs.unwrap_or(0.0)).abs() < 1e-6);
                }
            }
        }
    }
}

#[test]
fn the_three_seat_tree_follows_the_rules() {
    let game = three_seats(40.0, &PreflopActions::default(), RivalOverlap::Excluded);
    assert_eq!(game.seats(), [Seat::Btn, Seat::Sb, Seat::Bb]);

    let actions = |path: &str| -> String {
        let decision = &game.decisions()[decision(&game, path)];
        let names: Vec<_> = decision
            .actions
            .iter()
            .map(PreflopAction::to_string)
            .collect();
        format!("{}: {}", decision.seat, names.join(" "))
    };
    // 림프는 SB만 한다. 3벳부터는 올인만 남고, 올린 사람 다음 자리부터 다시 답한다.
    assert_eq!(actions(""), "btn: fold raise2bb allin");
    assert_eq!(actions("fold"), "sb: fold limp raise2bb allin");
    assert_eq!(actions("fold/limp"), "bb: check raise3bb allin");
    assert_eq!(actions("raise2bb/call"), "bb: fold call raise6bb allin");
    assert_eq!(actions("raise2bb/call/raise6bb"), "btn: fold call allin");
    assert_eq!(
        actions("raise2bb/call/raise6bb/fold"),
        "sb: fold call allin"
    );
    assert_eq!(actions("raise2bb/raise6bb"), "bb: fold call allin");
    assert_eq!(actions("raise2bb/raise6bb/call/allin"), "sb: fold call");
    assert_eq!(
        actions("raise2bb/raise6bb/call/allin/call"),
        "bb: fold call"
    );

    let end = |path: &str| game.ends().iter().find(|end| end.path == path).unwrap();
    let seen = end("raise2bb/call/call");
    assert_eq!((&seen.put[..], seen.all_in), (&[2.0, 2.0, 2.0][..], false));
    assert_eq!(seen.left, [Seat::Btn, Seat::Sb, Seat::Bb]);
    // 폴드한 자리가 낸 칩은 팟에 남는다.
    let called = end("raise2bb/call/allin/call/fold");
    assert_eq!(
        (&called.put[..], called.all_in),
        (&[40.0, 2.0, 40.0][..], true)
    );
    assert_eq!(called.left, [Seat::Btn, Seat::Bb]);
    let blinds = end("fold/fold");
    assert_eq!(
        (&blinds.put[..], &blinds.left[..]),
        (&[0.0, 0.5, 1.0][..], &[Seat::Bb][..])
    );

    let all_in = PreflopActions::all_in_or_fold();
    let game = three_seats(10.0, &all_in, RivalOverlap::Excluded);
    let paths: Vec<_> = game.decisions().iter().map(|d| d.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "",
            "fold",
            "fold/allin",
            "allin",
            "allin/fold",
            "allin/call"
        ]
    );
}

/// 플랍은 세 명까지 본다. 이미 셋이 같은 칩을 냈으면 다음 사람은 폴드하거나 올인한다.
#[test]
fn three_players_at_most_stay_in_the_hand() {
    let actions = PreflopActions::default();
    let model = TableModel::default();
    let game = TableGame::many(9, 15.0, &actions, &model, &even_equities()).unwrap();
    assert_eq!(game.seats(), Seat::ALL);
    assert!(game.ends().iter().all(|end| end.left.len() <= 3));
    let next = &game.decisions()[decision(&game, "raise2bb/fold/call/call")];
    assert_eq!(next.seat, Seat::Hj);
    assert_eq!(next.actions, [PreflopAction::Fold, PreflopAction::AllIn]);
    // 셋이 올인했으면 나머지는 폴드하는 수밖에 없어 결정이 없다.
    let end = |path: &str| game.ends().iter().position(|end| end.path == path);
    assert!(end("allin/call/call/fold/fold/fold/fold/fold/fold").is_some());
    assert!(matches!(
        TableGame::many(10, 15.0, &actions, &model, &even_equities()),
        Err(PreflopError::InvalidPlayers(10))
    ));
}

/// 앞사람이 언제나 폴드하면 작은 테이블과 같다.
#[test]
fn a_table_whose_first_seat_folds_is_the_smaller_table() {
    let actions = PreflopActions::default();
    let small = three_seats(15.0, &actions, RivalOverlap::Ignored);
    let solution = small.solve(&iterations(20)).unwrap();
    let model = TableModel::default();
    let large = TableGame::many(4, 15.0, &actions, &model, &even_equities()).unwrap();
    let frequencies = large.decisions().iter().map(|at| {
        let width = at.actions.len();
        let after = at
            .path
            .strip_prefix("fold")
            .map(|path| path.trim_start_matches('/'));
        match after {
            Some(path) => solution.strategy.frequencies[decision(&small, path)].clone(),
            // 첫 자리의 첫 행동은 폴드다. 첫 자리가 들어온 뒤는 오지 않는 곳이라 무엇이든 된다.
            None => (0..width)
                .map(|action| [f64::from(u8::from(action == 0)); HandClass::COUNT])
                .collect(),
        }
    });
    let strategy = PreflopStrategy {
        frequencies: frequencies.collect(),
    };
    let values = large.evaluate(&strategy).unwrap();
    assert_eq!(values.average_evs[0], 0.0);
    for (large, small) in values.average_evs[1..]
        .iter()
        .zip(&solution.values.average_evs)
    {
        assert!((large - small).abs() < 1e-9, "{large} {small}");
    }
}

/// 셋이 앉은 게임을 풀어, 버튼이 폴드한 뒤의 SB와 BB의 전략만 두 명짜리 게임의 모양으로 꺼낸다. 버튼이 폴드한
/// 카드가 남은 패에 주는 영향은 빼고 본다.
fn play_of_the_blinds(two: &PreflopGame, actions: &PreflopActions, count: u32) -> PreflopStrategy {
    let stack = two.starting_stack();
    let game = three_seats(stack, actions, RivalOverlap::Ignored);
    let solution = game.solve(&iterations(count)).unwrap();
    let paths = two.decisions().iter().map(|d| format!("fold/{}", d.path));
    PreflopStrategy {
        frequencies: paths
            .map(|path| decision(&game, path.trim_end_matches('/')))
            .map(|index| solution.strategy.frequencies[index].clone())
            .collect(),
    }
}

/// 완벽한 상대에게 한 판에 평균 잃는 양(bb).
fn loss_bb(two: &PreflopGame, values: &FlopValues, strategy: &PreflopStrategy) -> f64 {
    two.evaluate(values, strategy).unwrap().exploitability * 1.5
}

/// 버튼이 폴드하는 빈도가 반복마다 바뀌어 두 명짜리 풀이와 끝자리까지 같지는 않다. 그래서 전략을 그대로
/// 비교하지 않고, 두 명짜리 게임에서 거의 공략당하지 않는지로 확인한다.
#[test]
fn after_the_button_folds_all_in_or_fold_is_the_two_player_game() {
    let actions = PreflopActions::all_in_or_fold();
    let two = PreflopGame::new(10.0, &actions).unwrap();
    let strategy = play_of_the_blinds(&two, &actions, 500);
    let loss = loss_bb(&two, &FlopValues::new(), &strategy);
    assert!(loss < 1e-4, "{loss}");
}

/// 셋이 앉으면 SB가 플랍부터 먼저 행동한다. 그렇게 자리를 바꾼 두 명짜리 게임과 같고, 원래의 두 명짜리와는
/// 다르다.
#[test]
fn after_the_button_folds_the_small_blind_acts_first_on_the_flop() {
    let actions = PreflopActions::default();
    let two = PreflopGame::new(15.0, &actions).unwrap();
    let mut sb_first = FlopValues::new();
    for flop in two.flops() {
        let table = FlopValueTable::from_fn(|sb, bb| {
            let equity = all_in_matchup(sb, bb).equity();
            flop.pot * FACTOR * equity / (FACTOR * equity + 1.0 - equity)
        });
        sb_first.insert(flop.entry, table);
    }
    let strategy = play_of_the_blinds(&two, &actions, 100);
    let same = loss_bb(&two, &sb_first, &strategy);
    let swapped = loss_bb(&two, &two.equity_flop_values(FACTOR).unwrap(), &strategy);
    println!("SB가 먼저 {same}, 나중 {swapped}");
    assert!(same < 0.005 && swapped > 4.0 * same, "{same} {swapped}");
}

#[test]
fn nobody_gains_much_by_changing_alone() {
    let game = three_seats(10.0, &PreflopActions::default(), RivalOverlap::Excluded);
    let config = TableSolveConfig {
        target_gain_bb: 0.01,
        max_iterations: 1_000,
        ..TableSolveConfig::default()
    };
    let TableSolution {
        strategy,
        values,
        iterations,
        ..
    } = game.solve(&config).unwrap();
    assert!(iterations < 1_000);
    for gain in &values.deviation_gains {
        assert!((-1e-6..=0.01).contains(gain), "{gain}");
    }
    // 누군가 번 만큼 다른 누군가가 잃고, 핸드는 어디선가 꼭 끝난다.
    assert!(values.average_evs.iter().sum::<f64>().abs() < 1e-5);
    assert!((values.end_reaches.iter().sum::<f64>() - 1.0).abs() < 1e-5);
    assert_eq!(game.evaluate(&strategy).unwrap(), values);
}

/// 모두 폴드하거나 모두 올인하는 데서 시작해도 목표에 닿고, 둘이면 손익까지 같다.
///
/// 셋부터는 손익이 같다는 보장이 없다. 여기서 쓰는 가짜 승률표로는 출발점에 따라 0.01bb 넘게 다르다.
/// 거의 오지 않는 곳을 아예 풀지 않으면, 전략을 바꿔 그곳으로 가는 사람에게 아무도 대응하지 못한다.
#[test]
fn rarely_reached_spots_are_still_solved() {
    let game = three_seats(10.0, &PreflopActions::default(), RivalOverlap::Excluded);
    let config = TableSolveConfig {
        target_gain_bb: 0.01,
        max_iterations: 1_000,
        rare: 0.01,
    };
    let folds = |decision: &TableDecision| {
        (0..decision.actions.len())
            .map(|action| [f64::from(u8::from(action == 0)); HandClass::COUNT])
            .collect()
    };
    let start = PreflopStrategy {
        frequencies: game.decisions().iter().map(folds).collect(),
    };
    let solution = game.solve_from(&start, &config).unwrap();
    assert!(solution.iterations < config.max_iterations);
}

#[test]
fn any_start_reaches_the_target() {
    let all_in = PreflopActions::all_in_or_fold();
    let config = TableSolveConfig::default();
    let two = TableGame::two(10.0, &all_in, FACTOR).unwrap();
    let three = three_seats(10.0, &all_in, RivalOverlap::Excluded);
    for game in [two, three] {
        let usual = game.solve(&config).unwrap().values.average_evs;
        for chosen in [0, 1] {
            let one_action = |decision: &TableDecision| {
                (0..decision.actions.len())
                    .map(|action| [f64::from(u8::from(action == chosen)); HandClass::COUNT])
                    .collect()
            };
            let start = PreflopStrategy {
                frequencies: game.decisions().iter().map(one_action).collect(),
            };
            let moved = game.solve_from(&start, &config).unwrap();
            assert!(moved.iterations < config.max_iterations);
            let gains = &moved.values.deviation_gains;
            assert!(gains.iter().all(|&gain| gain <= config.target_gain_bb));
            if game.seats().len() == 2 {
                for (a, b) in usual.iter().zip(&moved.values.average_evs) {
                    assert!((a - b).abs() <= 2.0 * config.target_gain_bb, "{a} {b}");
                }
            }
        }
    }
}
