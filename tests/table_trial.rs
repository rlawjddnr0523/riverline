//! 카드를 실제로 나눠 주는 모의 실험. 상대끼리의 겹침까지 정확히 빼는 세 명의 풀이와 비교해 확인한다.

use gto_solver::{
    HandClass, PreflopActions, PreflopStrategy, RivalOverlap, SeatTrial, TableGame, TableModel,
    TableSolveConfig, TableTrialConfig, ThreeWayEquities, ThreeWayFavorite,
};

const CLASSES: usize = HandClass::COUNT;

/// 셋의 승률 대신 쓰는 아무 수. 두 상대를 바꿔도 같다. 진짜 표는 만드는 데 오래 걸린다.
fn odd_equities() -> ThreeWayEquities {
    let mut bytes = Vec::new();
    for own in 0..CLASSES {
        for a in 0..CLASSES {
            for b in a..CLASSES {
                let share = (own * 7_919 + (a + b) * 104_729 + a * b * 31) % 1_000 + 1;
                bytes.extend((share as u64).to_le_bytes());
            }
        }
    }
    ThreeWayEquities::from_bytes(&bytes).unwrap()
}

fn table(players: usize, overlap: RivalOverlap) -> TableGame {
    table_favoring(ThreeWayFavorite::LastToAct, players, overlap)
}

fn table_favoring(favorite: ThreeWayFavorite, players: usize, overlap: RivalOverlap) -> TableGame {
    let model = TableModel {
        three_way_factor: 0.7,
        three_way_favorite: favorite,
        overlap,
        ..TableModel::default()
    };
    let actions = PreflopActions::default();
    TableGame::many(players, 15.0, &actions, &model, &odd_equities()).unwrap()
}

fn rough_strategy(game: &TableGame, iterations: u32) -> PreflopStrategy {
    let config = TableSolveConfig {
        target_gain_bb: 0.0,
        max_iterations: iterations,
        ..TableSolveConfig::default()
    };
    game.solve(&config).unwrap().strategy
}

fn total_ev(seats: &[SeatTrial]) -> f64 {
    seats.iter().map(|seat| seat.average_ev.mean).sum()
}

/// 덜 푼 전략이라 혼자 바꿔 더 버는 양이 크다. 자리마다의 손익과 그 양이 정확한 계산과 맞아야 한다.
#[test]
fn three_seats_match_the_exact_values() {
    matches_the_exact_values(ThreeWayFavorite::LastToAct);
}

#[test]
fn three_seats_match_when_the_raiser_keeps_the_full_equity() {
    matches_the_exact_values(ThreeWayFavorite::Raiser);
}

fn matches_the_exact_values(favorite: ThreeWayFavorite) {
    let game = table_favoring(favorite, 3, RivalOverlap::Excluded);
    let strategy = rough_strategy(&game, 4);
    let exact = game.evaluate(&strategy).unwrap();
    let config = TableTrialConfig {
        deals: 1_200_000,
        ..TableTrialConfig::default()
    };
    let seats = game.trial(&strategy, &config).unwrap();
    for (index, seat) in seats.iter().enumerate() {
        let (ev, gain) = (exact.average_evs[index], exact.deviation_gains[index]);
        let (measured, error) = (seat.average_ev.mean, seat.average_ev.error);
        assert!(error < 0.005, "{error}");
        assert!((measured - ev).abs() < 4.0 * error, "{measured} {ev}");

        // 진짜 값은 재는 표본과 고르는 표본의 값 사이에 있고, 둘은 가깝다.
        assert!(gain > 0.05, "{gain}");
        let (low, high, error) = (seat.gain.mean, seat.chosen_gain, seat.gain.error);
        assert!(low < gain + 4.0 * error, "{low} {gain}");
        assert!(high > gain - 4.0 * error, "{high} {gain}");
        assert!(high - low < 0.03, "{low} {high}");
        let leaks: f64 = seat.leaks.iter().map(|leak| leak.gain).sum();
        assert!((leaks - low).abs() < 1e-9, "{leaks} {low}");
    }
}

/// 풀이는 넷부터 손익의 합이 0이 아니지만, 진짜로 나눠 주면 한 명이 번 만큼 나머지가 잃는다.
#[test]
fn dealt_hands_leave_no_money_over() {
    let game = table(4, RivalOverlap::Ignored);
    // 어디서나 모든 행동을 고르게 한다.
    let even = |actions: usize| vec![[1.0 / actions as f64; CLASSES]; actions];
    let strategy = PreflopStrategy {
        frequencies: game
            .decisions()
            .iter()
            .map(|decision| even(decision.actions.len()))
            .collect(),
    };
    let solved: f64 = game.evaluate(&strategy).unwrap().average_evs.iter().sum();
    assert!(solved.abs() > 1e-3, "{solved}");
    let config = TableTrialConfig {
        deals: 1_200,
        min_weight: 0.0,
        ..TableTrialConfig::default()
    };
    let seats = game.trial(&strategy, &config).unwrap();
    assert!(total_ev(&seats).abs() < 1e-6, "{}", total_ev(&seats));

    // 드문 가지를 줄여도 평균은 같다.
    let config = TableTrialConfig {
        deals: 60_000,
        min_weight: 1e-2,
        ..config
    };
    let thinned = game.trial(&strategy, &config).unwrap();
    for (all, thinned) in seats.iter().zip(&thinned) {
        let error = all.average_ev.error.hypot(thinned.average_ev.error);
        let gap = all.average_ev.mean - thinned.average_ev.mean;
        assert!(gap.abs() < 4.0 * error, "{gap} {error}");
    }
}

#[test]
fn the_result_depends_on_the_seed_and_not_on_the_threads() {
    let game = table(3, RivalOverlap::Excluded);
    let strategy = rough_strategy(&game, 2);
    let run = |threads: usize, seed: u64| {
        let config = TableTrialConfig {
            deals: 1_200,
            seed,
            ..TableTrialConfig::default()
        };
        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads);
        let pool = pool.build().unwrap();
        pool.install(|| game.trial(&strategy, &config).unwrap())
    };
    assert_eq!(run(1, 1), run(4, 1));
    assert_ne!(run(4, 1), run(4, 2));
}
