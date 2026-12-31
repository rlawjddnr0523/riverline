//! 여러 명이 앉은 게임에 플랍을 풀어 구한 가치표를 넣는 것과, 다듬은 전략의 테스트.

use gto_solver::{
    FlopValueTable, FlopValues, HandClass, Player, PreflopActions, PreflopError, PreflopGame,
    PreflopStrategy, RivalOverlap, Seat, TableEnd, TableFlop, TableGame, TableModel, TableStart,
    TableTrialConfig, ThreeWayEquities, all_in_matchup, flop_value_spot, parse_cards,
    table_flop_spot,
};

const FACTOR: f64 = PreflopGame::DEFAULT_OOP_FACTOR;
const TEMPERATURE: f64 = 0.015;

/// 두 명의 승률을 곱해 어림한 세 명의 승률.
fn equities() -> ThreeWayEquities {
    let classes: Vec<HandClass> = HandClass::all().collect();
    let versus: Vec<Vec<f64>> = classes
        .iter()
        .map(|&own| {
            let equity = |&rival| all_in_matchup(own, rival).equity();
            classes.iter().map(equity).collect()
        })
        .collect();
    let mut bytes = Vec::new();
    for versus in &versus {
        for a in 0..classes.len() {
            for b in a..classes.len() {
                let part = 1e6 * versus[a] * versus[b];
                bytes.extend((part as u64 + 1).to_le_bytes());
            }
        }
    }
    ThreeWayEquities::from_bytes(&bytes).unwrap()
}

fn table(players: usize, stack: f64, overlap: RivalOverlap) -> TableGame {
    let model = TableModel {
        overlap,
        ..TableModel::default()
    };
    TableGame::many(
        players,
        stack,
        &PreflopActions::default(),
        &model,
        &equities(),
    )
    .unwrap()
}

fn two(stack: f64) -> (PreflopGame, TableGame) {
    let actions = PreflopActions::default();
    (
        PreflopGame::new(stack, &actions).unwrap(),
        TableGame::two(stack, &actions, FACTOR).unwrap(),
    )
}

/// 결정마다 다른 빈도로 섞는 아무 전략.
fn mixed(game: &TableGame) -> PreflopStrategy {
    let decisions = game.decisions().iter().enumerate();
    let frequencies = decisions.map(|(index, decision)| {
        let count = decision.actions.len();
        let weight =
            |action: usize, class: usize| ((index + 3 * action + 5 * class) % 7 + 1) as f64;
        let frequency = |action, class| {
            weight(action, class) / (0..count).map(|other| weight(other, class)).sum::<f64>()
        };
        (0..count)
            .map(|action| std::array::from_fn(|class| frequency(action, class)))
            .collect()
    });
    PreflopStrategy {
        frequencies: frequencies.collect(),
    }
}

/// 클래스마다 달라 IP와 OOP를 바꿔 읽으면 드러나는 표.
fn lopsided(pot: f64) -> FlopValueTable {
    FlopValueTable::from_fn(|ip, oop| {
        pot * (ip.index() as f64 + 1.0) / (2.0 * oop.index() as f64 + 50.0)
    })
}

#[track_caller]
fn assert_close(a: f64, b: f64, tolerance: f64) {
    assert!((a - b).abs() <= tolerance, "{a} {b}");
}

fn flop<'a>(game: &'a TableGame, path: &str) -> &'a TableFlop {
    game.flops().iter().find(|flop| flop.path == path).unwrap()
}

#[test]
fn two_seats_with_flop_values_match_the_two_player_engine() {
    let (engine, mut game) = two(25.0);
    let mut values = FlopValues::new();
    for start in engine.flops() {
        let table = lopsided(start.pot);
        let index = game.flops().iter().position(|flop| flop.path == start.path);
        game.set_flop_values(index.unwrap(), Some(&table)).unwrap();
        values.insert(start.entry, table);
    }
    let strategy = mixed(&game);
    let expected = engine.evaluate(&values, &strategy).unwrap();
    let found = game.evaluate(&strategy).unwrap();
    assert_close(found.average_evs[0], expected.sb_average_ev, 1e-10);
    assert_close(found.average_evs[1], -expected.sb_average_ev, 1e-10);

    let reaches = game.flop_reaches(&strategy).unwrap();
    for (start, expected) in engine.flops().iter().zip(&expected.flops) {
        let index = game
            .flops()
            .iter()
            .position(|flop| flop.path == start.path)
            .unwrap();
        let (flop, reach) = (&game.flops()[index], &reaches[index]);
        assert_close(reach.reach, expected.reach, 1e-12);
        assert_eq!((flop.ip, flop.oop), (Seat::Sb, Seat::Bb));
        let cards = parse_cards("Ks7d2c").unwrap().try_into().unwrap();
        assert_eq!(
            table_flop_spot(flop, reach, cards, 1e-5).unwrap(),
            flop_value_spot(start, &expected.sb, &expected.bb, cards, 1e-5).unwrap()
        );
    }
}

#[test]
fn two_seats_smooth_to_the_same_answer_as_the_two_player_engine() {
    let (engine, game) = two(15.0);
    let values = engine.equity_flop_values(FACTOR).unwrap();
    let expected = engine.solve_smoothed(&values, TEMPERATURE).unwrap();
    for start in [TableStart::Fold, TableStart::Even, TableStart::AllIn] {
        let found = game.solve_smoothed(&start, TEMPERATURE).unwrap();
        assert_close(
            found.values.average_evs[0],
            expected.values.sb_average_ev,
            1e-4,
        );
        for (found, expected) in found
            .values
            .decisions
            .iter()
            .zip(&expected.values.decisions)
        {
            // 거의 오지 않는 결정은 가장 드문 행동의 빈도가 서로 달라 다르다.
            if expected.reach < 1e-4 {
                continue;
            }
            let pairs = found
                .average_frequencies
                .iter()
                .zip(&expected.average_frequencies);
            for (&found, &expected) in pairs {
                assert_close(found, expected, 0.002);
            }
        }
    }
}

#[test]
fn a_solved_flop_moves_chips_only_between_its_two_players() {
    for overlap in [RivalOverlap::Excluded, RivalOverlap::Ignored] {
        let mut game = table(3, 25.0, overlap);
        let strategy = mixed(&game);
        let reaches = game.flop_reaches(&strategy).unwrap();
        for (index, reach) in reaches.iter().enumerate() {
            let TableFlop { pot, ip, oop, .. } = game.flops()[index].clone();
            let mut evs = |share: f64| {
                let table = FlopValueTable::from_fn(|_, _| share * pot);
                game.set_flop_values(index, Some(&table)).unwrap();
                game.evaluate(&strategy).unwrap().average_evs
            };
            let moved: Vec<f64> = evs(0.75)
                .iter()
                .zip(evs(0.25))
                .map(|(a, b)| a - b)
                .collect();
            let chips = 0.5 * pot * reach.reach;
            for (seat, moved) in [Seat::Btn, Seat::Sb, Seat::Bb].into_iter().zip(moved) {
                let expected = if seat == ip {
                    chips
                } else if seat == oop {
                    -chips
                } else {
                    0.0
                };
                // 셋의 표는 32비트다. 겹침을 무시하면 여기에 이를 확률이 보는 자리마다 조금 다르다.
                let rounding = 2e-6;
                let tolerance = match overlap {
                    RivalOverlap::Excluded => rounding,
                    RivalOverlap::Ignored => rounding + 0.01 * expected.abs(),
                };
                assert_close(moved, expected, tolerance);
            }
        }
    }
}

#[test]
fn removing_the_values_brings_back_the_approximation() {
    let mut game = table(3, 15.0, RivalOverlap::Excluded);
    let strategy = mixed(&game);
    let before = game.evaluate(&strategy).unwrap();
    game.set_flop_values(0, Some(&lopsided(4.5))).unwrap();
    assert!(game.evaluate(&strategy).unwrap() != before);
    game.set_flop_values(0, None).unwrap();
    assert!(game.evaluate(&strategy).unwrap() == before);
}

#[test]
fn dealing_cards_uses_the_solved_values_too() {
    let mut game = table(3, 25.0, RivalOverlap::Excluded);
    let strategy = mixed(&game);
    for index in 0..game.flops().len() {
        let table = lopsided(game.flops()[index].pot);
        game.set_flop_values(index, Some(&table)).unwrap();
    }
    let expected = game.evaluate(&strategy).unwrap();
    let config = TableTrialConfig {
        deals: 400_000,
        ..TableTrialConfig::default()
    };
    let found = game.trial(&strategy, &config).unwrap();
    for (found, &expected) in found.iter().zip(&expected.average_evs) {
        assert_close(
            found.average_ev.mean,
            expected,
            5.0 * found.average_ev.error,
        );
    }
}

#[test]
fn flops_tell_who_acts_last_and_who_raised_last() {
    let game = table(3, 25.0, RivalOverlap::Excluded);
    let check = |path, ip, oop, aggressor, pot, effective_stack| {
        let found = flop(&game, path);
        assert_eq!(
            (found.ip, found.oop, found.aggressor),
            (ip, oop, aggressor),
            "{path}"
        );
        assert_eq!(
            (found.pot, found.effective_stack),
            (pot, effective_stack),
            "{path}"
        );
        let end = &game.ends()[found.end];
        assert_eq!(end.path, path);
    };
    let (ip, oop) = (Some(Player::Ip), Some(Player::Oop));
    check("raise2bb/fold/call", Seat::Btn, Seat::Bb, ip, 4.5, 23.0);
    check(
        "raise2bb/raise6bb/fold/call",
        Seat::Btn,
        Seat::Sb,
        oop,
        13.0,
        19.0,
    );
    check("fold/limp/check", Seat::Bb, Seat::Sb, None, 2.0, 24.0);
    check("fold/limp/raise3bb/call", Seat::Bb, Seat::Sb, ip, 6.0, 22.0);
    check("fold/raise2bb/call", Seat::Bb, Seat::Sb, oop, 4.0, 23.0);
}

#[test]
fn every_two_way_flop_is_listed_with_its_ranges() {
    let game = table(4, 25.0, RivalOverlap::Ignored);
    let sees_flop = |end: &&TableEnd| end.left.len() == 2 && !end.all_in;
    let paths: Vec<&str> = game
        .ends()
        .iter()
        .filter(sees_flop)
        .map(|end| end.path.as_str())
        .collect();
    let listed: Vec<&str> = game.flops().iter().map(|flop| flop.path.as_str()).collect();
    assert_eq!(listed, paths);

    let strategy = mixed(&game);
    let values = game.evaluate(&strategy).unwrap();
    let reaches = game.flop_reaches(&strategy).unwrap();
    assert_eq!(reaches.len(), listed.len());
    for (flop, reach) in game.flops().iter().zip(&reaches) {
        assert_eq!(reach.reach, values.end_reaches[flop.end]);
    }

    // CO가 레이즈하고 BB만 콜한 곳의 레인지는 두 사람의 빈도 그대로다.
    let path = "raise2bb/fold/fold/call";
    let index = listed.iter().position(|&listed| listed == path).unwrap();
    let frequency = |path: &str, action: &str| {
        let at = game
            .decisions()
            .iter()
            .position(|d| d.path == path)
            .unwrap();
        let mut actions = game.decisions()[at].actions.iter();
        let action = actions.position(|a| a.to_string() == action).unwrap();
        strategy.frequencies[at][action]
    };
    assert_eq!(reaches[index].ip, frequency("", "raise2bb"));
    assert_eq!(reaches[index].oop, frequency("raise2bb/fold/fold", "call"));
}

#[test]
fn three_seats_settle_near_equilibrium_from_different_starts() {
    let game = table(3, 10.0, RivalOverlap::Ignored);
    let solve = |start| game.solve_smoothed(&start, TEMPERATURE).unwrap().values;
    let (fold, all_in) = (solve(TableStart::Fold), solve(TableStart::AllIn));
    for (a, b) in fold.average_evs.iter().zip(&all_in.average_evs) {
        assert_close(*a, *b, 1e-3);
    }
    for gain in fold.deviation_gains.iter().chain(&all_in.deviation_gains) {
        assert!((0.0..0.005).contains(gain), "{gain}");
    }
}

#[test]
fn rejects_values_that_are_not_finite() {
    let (_, mut game) = two(25.0);
    let table = FlopValueTable::from_fn(|ip, oop| if ip == oop { f64::NAN } else { 1.0 });
    assert!(matches!(
        game.set_flop_values(0, Some(&table)),
        Err(PreflopError::InvalidTableFlopValue { .. })
    ));
    assert_eq!(
        game.solve_smoothed(&TableStart::Fold, 0.0).err(),
        Some(PreflopError::InvalidTemperature(0.0))
    );
}
