//! 그래픽카드의 계산이 CPU와 같은지. 그래픽카드가 있는 Windows에서 `--features gpu`일 때만 돈다.
#![cfg(all(any(windows, target_os = "macos"), feature = "gpu"))]

use gto_solver::gpu::{GpuError, Tuning, compare_tables, equities_on_gpu, solve_on_gpu};
use gto_solver::{
    FlopValueError, HandClass, Player, SpotConfig, parse_cards, solve, solve_flop,
    solve_flop_on_gpu,
};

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

/// 행동의 가치가 똑같은 핸드에서는 반올림이 고를 행동을 정하므로, 따로 푼 두 답은 다른 길로 균형에
/// 다가간다. 클래스 쌍 하나하나의 값은 달라도, 모든 쌍을 평균한 값은 균형의 값에서 플레이어 하나가 더
/// 얻을 수 있는 양(exploitability의 두 배까지)보다 멀 수 없다.
#[test]
fn a_flop_solved_on_the_gpu_carries_class_values() {
    for board in BOARDS {
        let mut spot = spot(board);
        spot.target_exploitability = 0.002;
        let results = [
            solve_flop(&spot).unwrap(),
            solve_flop_on_gpu(&spot).unwrap(),
        ];
        let [on_cpu, on_gpu] = &results;
        assert_eq!(on_gpu.values.player(), Player::Ip);
        assert_eq!(on_gpu.values.starting_pot(), spot.starting_pot);
        assert_eq!(on_gpu.values.effective_stack(), spot.effective_stack);
        let (mut sums, mut count) = ([0.0; 2], 0);
        for ip in HandClass::all() {
            for oop in HandClass::all() {
                let [cpu, gpu] = results.each_ref().map(|result| result.values.get(ip, oop));
                assert_eq!(cpu.pairs, gpu.pairs);
                assert_eq!(cpu.ev.is_some(), gpu.ev.is_some());
                let pairs = cpu.pairs;
                if let (Some(cpu), Some(gpu)) = (cpu.ev, gpu.ev) {
                    count += pairs;
                    for (sum, ev) in sums.iter_mut().zip([cpu, gpu]) {
                        *sum += ev * f64::from(pairs);
                    }
                }
            }
        }
        let [cpu, gpu] = sums.map(|sum| sum / f64::from(count) / spot.starting_pot);
        let limit = 2.0 * (on_cpu.exploitability + on_gpu.exploitability);
        assert!((cpu - gpu).abs() <= limit, "{board}: {cpu} {gpu}");
    }
}

#[test]
fn spots_the_gpu_cannot_solve_are_refused() {
    let turn = spot("Ks7d2c5h");
    let error = solve_flop_on_gpu(&turn).unwrap_err();
    assert_eq!(error, FlopValueError::Gpu(GpuError::NotFlop));
    // 스팟이 잘못됐으면 CPU와 같은 오류다.
    let mut empty = spot("Ks7d2c");
    empty.starting_pot = 0.0;
    let error = solve_flop_on_gpu(&empty).unwrap_err();
    assert_eq!(error, solve_flop(&empty).unwrap_err());
}
