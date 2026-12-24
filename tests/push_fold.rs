//! 2인 올인·폴드 게임의 평가와 풀이.
//!
//! 기대값은 손으로 계산하거나, 구현과 다르게 콤보 쌍을 하나씩 도는 계산으로 구한다.

use gto_solver::{
    Combo, HandClass, PushFoldConfig, PushFoldError, PushFoldSolution, PushFoldStrategy,
    PushFoldValues, all_in_matchup, evaluate_push_fold, solve_push_fold,
};

const CLASSES: usize = HandClass::COUNT;
/// 카드가 겹치지 않는 콤보 쌍의 수. 1,326 × 1,225.
const PAIRS: f64 = 1_624_350.0;
/// AA가 아무 두 장을 상대로 올인했을 때의 에퀴티. 널리 알려진 값이다.
const AA_EQUITY: f64 = 0.852037;

fn class(text: &str) -> usize {
    text.parse::<HandClass>().unwrap().index()
}

/// 모든 클래스가 같은 빈도인 전략.
fn uniform(all_in: f64, call: f64) -> PushFoldStrategy {
    PushFoldStrategy {
        all_in: [all_in; CLASSES],
        call: [call; CLASSES],
    }
}

/// 클래스마다 빈도가 제각각인 전략. 0과 1도 섞여 있다.
fn mixed() -> PushFoldStrategy {
    PushFoldStrategy {
        all_in: std::array::from_fn(|i| (i * 7 % 11) as f64 / 10.0),
        call: std::array::from_fn(|i| (i * 5 % 9) as f64 / 8.0),
    }
}

fn solve(starting_stack: f64) -> PushFoldSolution {
    solve_push_fold(&PushFoldConfig {
        starting_stack,
        ..PushFoldConfig::default()
    })
    .unwrap()
}

#[track_caller]
fn assert_close(actual: f64, expected: f64, tolerance: f64) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{actual} != {expected}"
    );
}

#[test]
fn always_folding_gives_up_the_small_blind_every_hand() {
    let values = evaluate_push_fold(10.0, &uniform(0.0, 0.0)).unwrap();

    // SB는 언제나 0.5bb를 잃고 BB가 얻는다.
    assert_close(values.sb_average_ev, -0.5, 1e-12);
    assert_close(values.bb_average_ev, 0.5, 1e-12);
    // BB가 콜하지 않으니 어떤 패로 올인해도 1bb를 얻고, BB는 올인을 받는 일이 없다.
    for ev in values.all_in_ev {
        assert_close(ev, 1.0, 1e-12);
    }
    assert_eq!(values.call_ev, [None; CLASSES]);
    assert_eq!(values.average_all_in, 0.0);
    assert_eq!(values.average_call, 0.0);
    // SB의 best response는 늘 올인(+1), BB는 고를 것이 없다(+0.5).
    // (1 + 0.5) / 2 = 0.75bb이고 시작 팟 1.5bb의 0.5배다.
    assert_close(values.sb_best_response_ev, 1.0, 1e-12);
    assert_close(values.bb_best_response_ev, 0.5, 1e-12);
    assert_close(values.exploitability, 0.5, 1e-12);
}

#[test]
fn always_going_all_in_and_calling_is_a_fair_gamble() {
    let stack = 10.0;
    let values = evaluate_push_fold(stack, &uniform(1.0, 1.0)).unwrap();

    // 두 사람이 같은 분포의 패로 늘 쇼다운하므로 평균은 0이다.
    assert_close(values.sb_average_ev, 0.0, 1e-12);
    assert_close(values.bb_average_ev, 0.0, 1e-12);
    // 팟 20bb 중 에퀴티만큼 가져오고 10bb를 냈다. 콜하는 BB도 같다.
    let aces = 20.0 * AA_EQUITY - 10.0;
    assert_close(values.all_in_ev[class("AA")], aces, 2e-5);
    assert_close(values.call_ev[class("AA")].unwrap(), aces, 2e-5);
    assert_eq!(values.average_all_in, 1.0);
    assert_eq!(values.average_call, 1.0);
}

#[test]
fn with_one_big_blind_all_in_and_call_with_everything_is_the_equilibrium() {
    // BB는 이미 올인이라 콜이 공짜고, SB는 에퀴티가 25%만 넘으면 2e - 1 > -0.5로 올인이
    // 낫다. 가장 약한 패도 아무 패 상대로 30%가 넘으므로 둘 다 더 얻을 것이 없다.
    let values = evaluate_push_fold(1.0, &uniform(1.0, 1.0)).unwrap();
    assert_close(values.exploitability, 0.0, 1e-12);

    let solution = solve(1.0);
    assert!(solution.values.exploitability <= PushFoldConfig::default().target_exploitability);
    assert_close(solution.values.sb_average_ev, 0.0, 1e-6);
}

#[test]
fn only_aces_go_all_in_and_call() {
    let stack = 10.0;
    let aces = class("AA");
    let mut strategy = uniform(0.0, 0.0);
    strategy.all_in[aces] = 1.0;
    strategy.call[aces] = 1.0;
    let values = evaluate_push_fold(stack, &strategy).unwrap();

    // AA의 콤보 쌍은 6 × 1,225 = 7,350개이고, 상대도 AA인 것은 6 × 1 = 6개다. 그 6개는
    // 에퀴티가 절반이라 손익이 0이고 나머지 7,344개에서 BB가 폴드해 1bb를 얻는다.
    assert_close(values.all_in_ev[aces], 7_344.0 / 7_350.0, 1e-12);
    assert_close(values.call_ev[aces].unwrap(), 0.0, 1e-12);
    // KK가 AA의 올인을 콜하면 에퀴티 약 18.05%다.
    assert_close(
        values.call_ev[class("KK")].unwrap(),
        20.0 * 0.1805 - 10.0,
        2e-3,
    );

    // SB: AA면 위와 같고 나머지 1,617,000개에서 0.5bb를 잃는다. BB는 그 반대를 얻는다.
    let average = (7_344.0 - 0.5 * 1_617_000.0) / PAIRS;
    assert_close(values.sb_average_ev, average, 1e-12);
    assert_close(values.bb_average_ev, -average, 1e-12);
    assert_close(values.average_all_in, 1.0 / 221.0, 1e-12);
    assert_close(values.average_call, 6.0 / 7_350.0, 1e-12);

    // BB: AA의 올인에 콜하려면 에퀴티가 45%를 넘어야 하는데 AA뿐이다. 이미 최선이다.
    assert_close(values.bb_best_response_ev, -average, 1e-12);
    // SB: 상대가 AA일 확률이 낮아 늘 올인이 최선이다. BB가 AA인 7,350개에서만 콜을 받아
    // 에퀴티 1 - 0.852037로 싸우고, 나머지에서는 1bb를 얻는다.
    let best = (1_617_000.0 + 7_350.0 * (20.0 * (1.0 - AA_EQUITY) - 10.0)) / PAIRS;
    assert_close(values.sb_best_response_ev, best, 1e-6);
    assert_close(values.exploitability, (best - average) / 2.0 / 1.5, 1e-6);
}

/// 콤보 쌍을 하나씩 돌며 행동과 결과를 그대로 따라간 평균.
struct ByComboPair {
    all_in_ev: Vec<f64>,
    call_ev: Vec<f64>,
    sb_average: f64,
    bb_average: f64,
    sb_best: f64,
    bb_best: f64,
}

fn by_combo_pair(stack: f64, strategy: &PushFoldStrategy) -> ByComboPair {
    let combos: Vec<(Combo, HandClass)> = (0..Combo::COUNT)
        .map(|index| Combo::from_index(index).unwrap())
        .map(|combo| (combo, HandClass::from(combo)))
        .collect();
    let equity: Vec<f64> = HandClass::all()
        .flat_map(|a| HandClass::all().map(move |b| all_in_matchup(a, b).equity()))
        .collect();
    // 클래스마다 [쌍의 수, 올인 손익], [올인을 받은 확률의 합, 콜 손익, SB가 폴드한 확률의 합].
    let mut sb = vec![[0.0; 2]; CLASSES];
    let mut bb = vec![[0.0; 3]; CLASSES];
    for &(x, a) in &combos {
        for &(y, b) in &combos {
            if y.overlaps(x.cards().into_iter().collect()) {
                continue;
            }
            let (a, b) = (a.index(), b.index());
            let (push, call) = (strategy.all_in[a], strategy.call[b]);
            // 이기면 상대의 스택을 얻고 지면 내 스택을 잃는다.
            let net = |win: f64| win * stack - (1.0 - win) * stack;
            sb[a][0] += 1.0;
            sb[a][1] += (1.0 - call) + call * net(equity[a * CLASSES + b]);
            bb[b][0] += push;
            bb[b][1] += push * net(equity[b * CLASSES + a]);
            bb[b][2] += 1.0 - push;
        }
    }
    let mean = |sum: f64| sum / PAIRS;
    let sb_with = |choose: &dyn Fn(usize, f64, f64) -> f64| {
        mean(
            (0..CLASSES)
                .map(|a| choose(a, -0.5 * sb[a][0], sb[a][1]))
                .sum(),
        )
    };
    let bb_with = |choose: &dyn Fn(usize, f64, f64) -> f64| {
        mean(
            (0..CLASSES)
                .map(|b| 0.5 * bb[b][2] + choose(b, -bb[b][0], bb[b][1]))
                .sum(),
        )
    };
    ByComboPair {
        all_in_ev: sb.iter().map(|[count, sum]| sum / count).collect(),
        call_ev: bb.iter().map(|[reach, sum, _]| sum / reach).collect(),
        sb_average: sb_with(&|a, fold, push| {
            fold * (1.0 - strategy.all_in[a]) + push * strategy.all_in[a]
        }),
        bb_average: bb_with(&|b, fold, call| {
            fold * (1.0 - strategy.call[b]) + call * strategy.call[b]
        }),
        sb_best: sb_with(&|_, fold, push| fold.max(push)),
        bb_best: bb_with(&|_, fold, call| fold.max(call)),
    }
}

#[test]
fn values_match_a_walk_over_every_combo_pair() {
    for (stack, strategy) in [(7.5, mixed()), (10.0, solve(10.0).strategy)] {
        let expected = by_combo_pair(stack, &strategy);
        let values = evaluate_push_fold(stack, &strategy).unwrap();
        for i in 0..CLASSES {
            assert_close(values.all_in_ev[i], expected.all_in_ev[i], 1e-9);
            assert_close(values.call_ev[i].unwrap(), expected.call_ev[i], 1e-9);
        }
        assert_close(values.sb_average_ev, expected.sb_average, 1e-9);
        assert_close(values.bb_average_ev, expected.bb_average, 1e-9);
        assert_close(values.sb_best_response_ev, expected.sb_best, 1e-9);
        assert_close(values.bb_best_response_ev, expected.bb_best, 1e-9);
        assert_close(
            values.exploitability,
            (expected.sb_best + expected.bb_best) / 2.0 / 1.5,
            1e-9,
        );
    }
}

#[test]
fn average_profits_add_up_to_zero() {
    for stack in [1.0, 2.0, 13.7, 100.0] {
        for strategy in [mixed(), uniform(0.3, 0.8), solve(stack).strategy] {
            let values = evaluate_push_fold(stack, &strategy).unwrap();
            // 두 값은 각자의 에퀴티로 따로 더한 것이다.
            assert_close(values.sb_average_ev + values.bb_average_ev, 0.0, 1e-10);
            assert!(values.exploitability >= 0.0);
        }
    }
}

#[test]
fn every_stack_is_solved_to_the_target() {
    for stack in [5.0, 10.0, 15.0, 20.0, 25.0, 40.0] {
        let solution = solve(stack);
        let PushFoldValues {
            exploitability,
            sb_average_ev,
            bb_average_ev,
            ..
        } = solution.values;
        let target = PushFoldConfig::default().target_exploitability;
        assert!(exploitability <= target, "{stack}bb: {exploitability}");
        assert_close(sb_average_ev + bb_average_ev, 0.0, 1e-12);

        // 결과의 값은 모두 돌려준 평균 전략에서 나온 것이다.
        assert_eq!(
            evaluate_push_fold(stack, &solution.strategy).unwrap(),
            solution.values,
            "{stack}bb"
        );
    }
}

#[test]
fn aces_always_go_all_in_and_call() {
    let aces = class("AA");
    for stack in [1.0, 5.0, 10.0, 15.0, 20.0, 25.0, 40.0, 100.0] {
        let PushFoldSolution {
            strategy, values, ..
        } = solve(stack);
        // 평균 전략에는 절반씩 섞어 시작한 첫 반복이 조금 남는다.
        assert!(strategy.all_in[aces] > 0.999, "{stack}bb");
        assert!(strategy.call[aces] > 0.999, "{stack}bb");
        assert!(values.all_in_ev[aces] > PushFoldValues::SB_FOLD_EV + 1.0);
        assert!(values.call_ev[aces].unwrap() > PushFoldValues::BB_FOLD_EV + 1.0);
    }
}

#[test]
fn solving_stops_at_the_iteration_limit() {
    let solution = solve_push_fold(&PushFoldConfig {
        starting_stack: 10.0,
        target_exploitability: 0.0,
        max_iterations: 7,
    })
    .unwrap();
    // 목표에 못 미쳐도 그때까지의 결과와 실제 exploitability를 돌려준다.
    assert_eq!(solution.iterations, 7);
    assert!(solution.values.exploitability > 0.0);
}

#[test]
fn bad_input_is_rejected() {
    let config = |starting_stack| PushFoldConfig {
        starting_stack,
        ..PushFoldConfig::default()
    };
    for stack in [0.0, 0.999, -5.0, 1e10, f64::INFINITY, f64::NAN] {
        for error in [
            solve_push_fold(&config(stack)).unwrap_err(),
            evaluate_push_fold(stack, &uniform(0.5, 0.5)).unwrap_err(),
        ] {
            assert!(
                matches!(error, PushFoldError::InvalidStartingStack(_)),
                "{stack}"
            );
            assert!(error.to_string().contains("1bb 이상"), "{error}");
        }
    }
    for target in [-0.1, f64::NAN] {
        let error = solve_push_fold(&PushFoldConfig {
            target_exploitability: target,
            ..config(10.0)
        });
        assert!(matches!(
            error,
            Err(PushFoldError::InvalidTargetExploitability(_))
        ));
    }
    assert_eq!(
        solve_push_fold(&PushFoldConfig {
            max_iterations: 0,
            ..config(10.0)
        }),
        Err(PushFoldError::ZeroMaxIterations)
    );
    for frequency in [-0.1, 1.1, f64::NAN] {
        let mut strategy = uniform(0.5, 0.5);
        strategy.call[class("72o")] = frequency;
        let error = evaluate_push_fold(10.0, &strategy).unwrap_err();
        assert!(error.to_string().contains("72o"), "{error}");
    }
}
