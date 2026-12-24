//! 그래픽카드의 계산이 CPU와 같은지. 그래픽카드가 있는 Windows에서 `--features gpu`일 때만 돈다.
#![cfg(all(windows, feature = "gpu"))]

use gto_solver::gpu::{Tuning, compare_tables, equities_on_gpu, solve_on_gpu};
use gto_solver::{Player, SpotConfig, parse_cards, solve};

/// `board`에서 푸는 작은 스팟. 두 레인지가 서로 다르다.
fn spot(board: &str) -> SpotConfig {
    SpotConfig {
        board: parse_cards(board).unwrap(),
        oop_range: "TT+,A9s+,KQs,87s".parse().unwrap(),
        ip_range: "88+,AJs+,KQs,AKo,76s".parse().unwrap(),
        starting_pot: 5.5,
        effective_stack: 22.5,
        previous_aggressor: Some(Player::Ip),
        ..SpotConfig::default()
    }
}

/// 레인보우, 투톤, 모노톤, 페어. 수트를 묶는 방법이 저마다 다르다.
const BOARDS: [&str; 4] = ["Ks7d2c", "Ks7s2c", "Ks7s2s", "KsKd7c"];

#[test]
fn one_iteration_matches_the_cpu() {
    for board in BOARDS {
        for iterations in [1, 7] {
            let (differences, [on_cpu, on_gpu]) =
                compare_tables(&spot(board), Tuning::default(), iterations, true).unwrap();
            for difference in differences {
                let relative = difference.root_mean_square / difference.scale;
                assert!(relative < 1e-6, "{board} {iterations}회: {difference:?}");
            }
            assert!((on_cpu - on_gpu).abs() < 1e-6, "{board}: {on_cpu} {on_gpu}");
        }
    }
}

#[test]
fn equities_match_the_cpu() {
    for board in BOARDS {
        let mut spot = spot(board);
        spot.max_iterations = 1;
        let solution = solve(&spot).unwrap();
        for (player, path) in [(Player::Oop, ""), (Player::Ip, "check")] {
            let on_cpu = solution.node_at(path).unwrap().combos;
            let on_gpu = equities_on_gpu(&spot, Tuning::default(), player).unwrap();
            assert_eq!(on_cpu.len(), on_gpu.len());
            for (combo, on_gpu) in on_cpu.iter().zip(on_gpu) {
                let difference = f64::from(combo.equity.unwrap()) - on_gpu.unwrap();
                assert!(difference.abs() < 1e-6, "{board} {}", combo.combo);
            }
        }
    }
}

#[test]
fn solving_reaches_the_target_and_repeats_exactly() {
    let mut spot = spot("Ks7s2c");
    spot.target_exploitability = 0.002;
    let tuning = Tuning {
        verify: true,
        ..Tuning::default()
    };
    let [first, second] = [(), ()].map(|()| solve_on_gpu(&spot, tuning, |_| {}).unwrap());
    let verified = first.1.verified.unwrap();
    assert!(first.0.exploitability() <= 0.002);
    assert!((first.0.exploitability() - verified.exploitability).abs() < 1e-6);
    assert_eq!(first.1.verified, second.1.verified);
    assert_eq!(first.0.root(), second.0.root());
}
