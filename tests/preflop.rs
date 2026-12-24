//! 플랍 이후의 가치표를 받은 2인 프리플랍 게임의 평가와 풀이.
//!
//! 기대값은 손으로 계산하거나, 구현과 다르게 콤보 쌍을 하나씩 도는 계산으로 구한다.

use gto_solver::{
    Combo, DecisionValues, FlopEntry, FlopValueTable, FlopValues, HandClass, IterationConfig,
    PreflopActions, PreflopError, PreflopGame, PreflopPlayer, PreflopSolveConfig, PreflopStrategy,
    PushFoldConfig, RaiseResponse, all_in_matchup, solve_push_fold,
};

const CLASSES: usize = HandClass::COUNT;
/// 카드가 겹치지 않는 콤보 쌍의 수. 1,326 × 1,225.
const PAIRS: f64 = 1_624_350.0;
/// AA가 아무 두 장을 상대로 올인했을 때의 에퀴티. 널리 알려진 값이다.
const AA_EQUITY: f64 = 0.852037;

/// 기본 게임의 결정 노드. 아래의 전략도 이 순서로 적는다.
const PATHS: [&str; 10] = [
    "",
    "limp",
    "limp/raise3bb",
    "limp/raise3bb/allin",
    "limp/allin",
    "raise2bb",
    "raise2bb/raise6bb",
    "raise2bb/raise6bb/allin",
    "raise2bb/allin",
    "allin",
];

fn game(starting_stack: f64) -> PreflopGame {
    PreflopGame::new(starting_stack, &PreflopActions::default()).unwrap()
}

/// 모든 클래스가 같은 빈도인 전략. 결정, 행동 순으로 적는다.
fn uniform(frequencies: [&[f64]; 10]) -> PreflopStrategy {
    PreflopStrategy {
        frequencies: frequencies
            .iter()
            .map(|actions| actions.iter().map(|&f| [f; CLASSES]).collect())
            .collect(),
    }
}

/// 클래스와 무관하게 값이 하나인 가치표. 순서는 `FlopEntry::ALL`이다.
fn flat_values(sb_values: [f64; 4]) -> FlopValues {
    let mut values = FlopValues::new();
    for (entry, value) in FlopEntry::ALL.into_iter().zip(sb_values) {
        values.insert(entry, FlopValueTable::from_fn(|_, _| value));
    }
    values
}

fn target(target_exploitability: f64) -> PreflopSolveConfig {
    PreflopSolveConfig {
        target_exploitability,
        ..PreflopSolveConfig::default()
    }
}

#[track_caller]
fn assert_close(actual: f64, expected: f64, tolerance: f64) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{actual} != {expected}"
    );
}

/// 결정에 이른 클래스 전체에서 행동 하나의 평균 EV.
fn mean_ev(decision: &DecisionValues, action: usize) -> f64 {
    let weighted = decision
        .class_reach
        .iter()
        .zip(&decision.action_evs[action])
        .map(|(reach, ev)| reach * ev.unwrap());
    weighted.sum::<f64>() / decision.reach
}

fn paths(game: &PreflopGame) -> Vec<&str> {
    game.decisions().iter().map(|d| d.path.as_str()).collect()
}

#[test]
fn the_default_game_has_ten_decisions_and_four_flops() {
    use PreflopPlayer::{Bb, Sb};
    for stack in [10.0, 15.0, 25.0, 40.0] {
        let game = game(stack);
        assert_eq!(paths(&game), PATHS);
        let players = [Sb, Bb, Sb, Bb, Sb, Bb, Sb, Bb, Sb, Bb];
        let actions = [
            "fold limp raise2bb allin",
            "check raise3bb allin",
            "fold call allin",
            "fold call",
            "fold call",
            "fold call raise6bb allin",
            "fold call allin",
            "fold call",
            "fold call",
            "fold call",
        ];
        for ((decision, player), actions) in game.decisions().iter().zip(players).zip(actions) {
            assert_eq!(decision.player, player, "{}", decision.path);
            let names: Vec<String> = decision.actions.iter().map(|a| a.to_string()).collect();
            assert_eq!(names.join(" "), actions, "{}", decision.path);
        }
        let flops: Vec<_> = game
            .flops()
            .iter()
            .map(|f| (f.entry, f.path.as_str(), f.pot, f.effective_stack))
            .collect();
        let expected = [
            (FlopEntry::LimpCheck, "limp/check", 2.0, stack - 1.0),
            (
                FlopEntry::LimpRaiseCall,
                "limp/raise3bb/call",
                6.0,
                stack - 3.0,
            ),
            (FlopEntry::RaiseCall, "raise2bb/call", 4.0, stack - 2.0),
            (
                FlopEntry::ThreeBetCall,
                "raise2bb/raise6bb/call",
                12.0,
                stack - 6.0,
            ),
        ];
        assert_eq!(flops, expected);
    }
}

#[test]
fn raises_that_reach_the_stack_are_left_out() {
    // 6bb에서 3벳 6bb는 올인과 같다.
    assert_eq!(
        paths(&game(6.0)),
        [
            "",
            "limp",
            "limp/raise3bb",
            "limp/raise3bb/allin",
            "limp/allin",
            "raise2bb",
            "raise2bb/allin",
            "allin"
        ]
    );
    assert_eq!(
        paths(&game(2.0)),
        ["", "limp", "limp/allin", "allin"],
        "2bb 레이즈도 3bb 레이즈도 올인이다"
    );
    // 1bb에서는 림프도 올인이다.
    assert_eq!(paths(&game(1.0)), ["", "allin"]);
}

#[test]
fn any_action_can_be_removed() {
    let all = PreflopActions::default();
    let no_all_in = |response: RaiseResponse| RaiseResponse {
        all_in: false,
        ..response
    };
    let without_all_in = PreflopActions {
        open_all_in: false,
        limp_all_in: false,
        versus_limp_raise: no_all_in(all.versus_limp_raise),
        versus_open_raise: no_all_in(all.versus_open_raise),
        versus_three_bet: no_all_in(all.versus_three_bet),
        ..all.clone()
    };
    let game = PreflopGame::new(25.0, &without_all_in).unwrap();
    assert_eq!(
        paths(&game),
        ["", "limp", "limp/raise3bb", "raise2bb", "raise2bb/raise6bb"]
    );
    assert_eq!(game.flops().len(), 4);

    let raise_or_fold = PreflopActions {
        limp: false,
        open_raise: Some(2.5),
        three_bet: None,
        versus_open_raise: RaiseResponse {
            call: false,
            all_in: true,
        },
        ..all
    };
    let game = PreflopGame::new(25.0, &raise_or_fold).unwrap();
    assert_eq!(
        paths(&game),
        ["", "raise2.5bb", "raise2.5bb/allin", "allin"]
    );
    assert!(game.flops().is_empty());
    // 플랍에 이르는 길이 없으면 가치표도 필요 없다.
    game.solve(&FlopValues::new(), &target(1e-4)).unwrap();
}

#[test]
fn averages_match_a_hand_calculation() {
    let game = game(10.0);
    // 플랍부터 SB가 가져오는 칩. 7은 팟(6)보다 크고 -0.5는 0보다 작다. 낸 칩을 빼면 SB의 손익은
    //   림프-체크 0.8 - 1 = -0.2,  림프-3bb-콜 7 - 3 = 4,
    //   2bb-콜 -0.5 - 2 = -2.5,    2bb-6bb-콜 5 - 6 = -1 이다.
    let values = flat_values([0.8, 7.0, -0.5, 5.0]);
    let strategy = uniform([
        &[0.1, 0.4, 0.3, 0.2],
        &[0.5, 0.3, 0.2],
        &[0.5, 0.3, 0.2],
        &[0.6, 0.4],
        &[0.7, 0.3],
        &[0.3, 0.4, 0.2, 0.1],
        &[0.5, 0.25, 0.25],
        &[0.8, 0.2],
        &[0.9, 0.1],
        &[0.75, 0.25],
    ]);
    let result = game.evaluate(&values, &strategy).unwrap();

    // 모든 클래스가 같은 빈도라 올인하고 콜한 핸드는 두 사람의 패 분포가 같아 평균 손익이 0이다.
    // SB의 평균 손익을 끝에서부터 구하면
    //   3bb 레이즈에 올인: 0.6×3 + 0.4×0 = 1.8
    //   3bb 레이즈를 받음: 0.5×(-1) + 0.3×4 + 0.2×1.8 = 1.06
    //   림프에 올인을 받음: 0.7×(-1) + 0.3×0 = -0.7
    //   림프: 0.5×(-0.2) + 0.3×1.06 + 0.2×(-0.7) = 0.078
    //   6bb 3벳에 올인: 0.8×6 + 0.2×0 = 4.8
    //   6bb 3벳을 받음: 0.5×(-2) + 0.25×(-1) + 0.25×4.8 = -0.05
    //   2bb에 올인을 받음: 0.9×(-2) + 0.1×0 = -1.8
    //   2bb: 0.3×1 + 0.4×(-2.5) + 0.2×(-0.05) + 0.1×(-1.8) = -0.89
    //   올인: 0.75×1 + 0.25×0 = 0.75
    let decision = |path: &str| &result.decisions[PATHS.iter().position(|p| *p == path).unwrap()];
    let check = |path: &str, evs: &[f64]| {
        for (action, &ev) in evs.iter().enumerate() {
            assert_close(mean_ev(decision(path), action), ev, 1e-12);
        }
    };
    check("", &[-0.5, 0.078, -0.89, 0.75]);
    check("limp/raise3bb", &[-1.0, 4.0, 1.8]);
    check("limp/allin", &[-1.0, 0.0]);
    check("raise2bb/raise6bb", &[-2.0, -1.0, 4.8]);
    check("raise2bb/allin", &[-2.0, 0.0]);
    // BB의 행동은 SB의 손익을 뒤집은 것이다.
    check("limp", &[0.2, -1.06, 0.7]);
    check("limp/raise3bb/allin", &[-3.0, 0.0]);
    check("raise2bb", &[-1.0, 2.5, 0.05, 1.8]);
    check("raise2bb/raise6bb/allin", &[-6.0, 0.0]);
    check("allin", &[-1.0, 0.0]);
    // 플랍까지의 값은 클래스와 무관하므로 평균이 아니라 클래스마다 맞아야 한다.
    for class in 0..CLASSES {
        let ev = decision("limp/raise3bb").action_evs[1][class].unwrap();
        assert_close(ev, 4.0, 1e-12);
        let ev = decision("raise2bb").action_evs[1][class].unwrap();
        assert_close(ev, 2.5, 1e-12);
    }

    // 0.1×(-0.5) + 0.4×0.078 + 0.3×(-0.89) + 0.2×0.75 = -0.1358
    assert_close(result.sb_average_ev, -0.1358, 1e-12);
    assert_close(result.bb_average_ev, 0.1358, 1e-12);

    // 도달 확률은 지나온 빈도의 곱이다.
    let reaches = [1.0, 0.4, 0.12, 0.024, 0.08, 0.3, 0.06, 0.015, 0.03, 0.2];
    for (decision, reach) in result.decisions.iter().zip(reaches) {
        assert_close(decision.reach, reach, 1e-12);
        assert_close(decision.class_reach.iter().sum(), reach, 1e-12);
    }
    assert_close(decision("limp/raise3bb").average_frequencies[2], 0.2, 1e-12);
    // (SB가 자기 행동으로 올 확률, BB가 자기 행동으로 올 확률)
    let ranges = [(0.4, 0.5), (0.4 * 0.3, 0.3), (0.3, 0.4), (0.3 * 0.25, 0.2)];
    for (flop, (sb, bb)) in result.flops.iter().zip(ranges) {
        assert_close(flop.reach, sb * bb, 1e-12);
        for class in 0..CLASSES {
            assert_close(flop.sb[class], sb, 1e-12);
            assert_close(flop.bb[class], bb, 1e-12);
        }
    }
}

#[test]
fn best_responses_plan_for_the_second_decision() {
    // 아무도 올인하지 않고, 올인을 받으면 늘 폴드한다. 그래서 쇼다운 없이 손으로 계산된다.
    // SB의 플랍 손익은 위의 예와 같이 -0.2, 4, -2.5, -1이다.
    let game = game(10.0);
    let values = flat_values([0.8, 7.0, -0.5, 5.0]);
    let strategy = uniform([
        &[0.2, 0.5, 0.3, 0.0],
        &[0.5, 0.5, 0.0],
        &[0.5, 0.5, 0.0],
        &[1.0, 0.0],
        &[1.0, 0.0],
        &[0.2, 0.5, 0.3, 0.0],
        &[0.6, 0.4, 0.0],
        &[1.0, 0.0],
        &[1.0, 0.0],
        &[1.0, 0.0],
    ]);
    let result = game.evaluate(&values, &strategy).unwrap();

    // 림프: 0.5×(-0.2) + 0.5×(0.5×(-1) + 0.5×4) = 0.65
    // 2bb: 0.2×1 + 0.5×(-2.5) + 0.3×(0.6×(-2) + 0.4×(-1)) = -1.53
    // 평균: 0.2×(-0.5) + 0.5×0.65 + 0.3×(-1.53) = -0.234
    assert_close(result.sb_average_ev, -0.234, 1e-12);
    assert_close(result.bb_average_ev, 0.234, 1e-12);

    // SB의 best response
    //   림프하고 3bb를 받으면 폴드 -1, 콜 4, 올인 3 중 콜. 림프 = 0.5×(-0.2) + 0.5×4 = 1.9
    //   2bb에 6bb를 받으면 폴드 -2, 콜 -1, 올인 6 중 올인. 2bb = 0.2 - 1.25 + 0.3×6 = 0.75
    //   폴드 -0.5, 올인 1. 그래서 림프로 1.9를 얻는다.
    assert_close(result.sb_best_response_ev, 1.9, 1e-12);
    // BB의 best response
    //   림프에: 체크 0.2, 3bb 0.5×1 + 0.5×(-4) = -1.5, 올인 1 중 올인
    //   2bb에: 폴드 -1, 콜 2.5, 6bb 0.6×2 + 0.4×1 = 1.6, 올인 2 중 콜
    //   0.2×0.5 + 0.5×1 + 0.3×2.5 = 1.35
    assert_close(result.bb_best_response_ev, 1.35, 1e-12);
    assert_close(result.exploitability, (1.9 + 1.35) / 2.0 / 1.5, 1e-12);

    // 아무도 올인하지 않으므로 올인을 받는 결정에는 이르지 않는다.
    let after_all_in = &result.decisions[9];
    assert_eq!(after_all_in.reach, 0.0);
    assert_eq!(after_all_in.average_frequencies, [0.0, 0.0]);
    assert_eq!(after_all_in.action_evs[1], [None; CLASSES]);
}

#[test]
fn aces_raise_and_call_the_all_in() {
    // SB는 AA만 2bb로 올리고 나머지는 폴드한다. BB는 늘 올인하고 AA는 콜한다.
    let game = game(10.0);
    let fold: &[f64] = &[1.0, 0.0];
    let mut strategy = uniform([
        &[1.0, 0.0, 0.0, 0.0],
        &[1.0, 0.0, 0.0],
        &[1.0, 0.0, 0.0],
        fold,
        fold,
        &[0.0, 0.0, 0.0, 1.0],
        &[1.0, 0.0, 0.0],
        fold,
        fold,
        fold,
    ]);
    let aces = "AA".parse::<HandClass>().unwrap().index();
    strategy.frequencies[0][0][aces] = 0.0;
    strategy.frequencies[0][2][aces] = 1.0;
    strategy.frequencies[8][0][aces] = 0.0;
    strategy.frequencies[8][1][aces] = 1.0;
    let result = game.evaluate(&flat_values([0.0; 4]), &strategy).unwrap();

    // 팟 20bb 중 에퀴티만큼 가져오고 10bb를 냈다.
    let profit = 20.0 * AA_EQUITY - 10.0;
    let evs = &result.decisions[0].action_evs;
    assert_close(evs[2][aces].unwrap(), profit, 2e-5);
    // 다른 패는 2bb를 내고 폴드한다.
    assert_close(evs[2][aces + 1].unwrap(), -2.0, 1e-12);
    // AA의 콤보 쌍은 6 × 1,225 = 7,350개이고 나머지에서는 0.5bb를 잃는다.
    let average = (7_350.0 * profit - 0.5 * (PAIRS - 7_350.0)) / PAIRS;
    assert_close(result.sb_average_ev, average, 1e-7);
    assert_close(result.bb_average_ev, -average, 1e-7);
    assert_close(result.decisions[5].reach, 1.0 / 221.0, 1e-12);
}

/// 단순 계산에 쓰는 한 플레이어의 전략. 자기 결정, 행동 순이고 안 쓰는 칸은 0이다.
///
/// SB: 첫 결정, 3bb를 받음, 림프 뒤 올인을 받음, 6bb를 받음, 2bb 뒤 올인을 받음.
/// BB: 림프를 받음, 3bb 뒤 올인을 받음, 2bb를 받음, 6bb 뒤 올인을 받음, 첫 올인을 받음.
type Plan = [[f64; 4]; 5];

/// 콤보 쌍 하나에서 SB의 손익.
struct Payoffs {
    limp_check: f64,
    limp_raise_call: f64,
    raise_call: f64,
    three_bet_call: f64,
    showdown: f64,
}

/// 게임을 처음부터 그대로 따라가며 구한 SB의 손익.
fn sb_profit(sb: &Plan, bb: &Plan, pay: &Payoffs) -> f64 {
    let [fold, limp, raise, all_in] = sb[0];
    let after_limp = {
        let [check, raise, all_in, _] = bb[0];
        let after_raise = {
            let [fold, call, all_in, _] = sb[1];
            -fold + call * pay.limp_raise_call + all_in * (3.0 * bb[1][0] + bb[1][1] * pay.showdown)
        };
        check * pay.limp_check
            + raise * after_raise
            + all_in * (-sb[2][0] + sb[2][1] * pay.showdown)
    };
    let after_raise = {
        let [fold, call, raise, all_in] = bb[2];
        let after_three_bet = {
            let [fold, call, all_in, _] = sb[3];
            -2.0 * fold
                + call * pay.three_bet_call
                + all_in * (6.0 * bb[3][0] + bb[3][1] * pay.showdown)
        };
        fold + call * pay.raise_call
            + raise * after_three_bet
            + all_in * (-2.0 * sb[4][0] + sb[4][1] * pay.showdown)
    };
    -0.5 * fold
        + limp * after_limp
        + raise * after_raise
        + all_in * (bb[4][0] + bb[4][1] * pay.showdown)
}

fn pure(action: usize) -> [f64; 4] {
    std::array::from_fn(|a| f64::from(u8::from(a == action)))
}

/// 결정 하나에 이르기까지의 행동: (그 플레이어의 몇 번째 결정, 행동).
type Way = &'static [(usize, usize)];
/// `PATHS`의 순서대로 (결정하는 플레이어, 그의 결정 번호, 행동 수, SB의 길, BB의 길).
const WAYS: [(PreflopPlayer, usize, usize, Way, Way); 10] = [
    (PreflopPlayer::Sb, 0, 4, &[], &[]),
    (PreflopPlayer::Bb, 0, 3, &[(0, 1)], &[]),
    (PreflopPlayer::Sb, 1, 3, &[(0, 1)], &[(0, 1)]),
    (PreflopPlayer::Bb, 1, 2, &[(0, 1), (1, 2)], &[(0, 1)]),
    (PreflopPlayer::Sb, 2, 2, &[(0, 1)], &[(0, 2)]),
    (PreflopPlayer::Bb, 2, 4, &[(0, 2)], &[]),
    (PreflopPlayer::Sb, 3, 3, &[(0, 2)], &[(2, 2)]),
    (PreflopPlayer::Bb, 3, 2, &[(0, 2), (3, 2)], &[(2, 2)]),
    (PreflopPlayer::Sb, 4, 2, &[(0, 2)], &[(2, 3)]),
    (PreflopPlayer::Bb, 4, 2, &[(0, 3)], &[]),
];

/// 결정 하나까지 `plan`의 행동으로 올 확률과, 그 길을 벗어나는 확률을 0으로 지운 전략.
///
/// 지운 전략의 손익은 그 길로 간 경우만 (확률을 곱해) 더한 값이 된다.
fn along(plan: &Plan, way: Way) -> (f64, Plan) {
    let mut plan = *plan;
    let mut reach = 1.0;
    for &(decision, action) in way {
        let frequency = plan[decision][action];
        reach *= frequency;
        plan[decision] = [0.0; 4];
        plan[decision][action] = frequency;
    }
    (reach, plan)
}

/// 결정 하나까지 일부러 오고 거기서 `action`을 하는 전략. 그 뒤로는 `plan`을 따른다.
fn forced(plan: &Plan, way: Way, decision: usize, action: usize) -> Plan {
    let mut plan = *plan;
    for &(decision, action) in way {
        plan[decision] = pure(action);
    }
    plan[decision] = pure(action);
    plan
}

#[test]
fn values_match_a_walk_over_every_combo_pair() {
    let stack = 10.0;
    let game = game(stack);
    // 클래스 쌍과 플랍마다 제각각이고, 0보다 작거나 팟보다 큰 값도 있다.
    let table = |flop: usize, a: usize, b: usize| {
        let pot = [2.0, 6.0, 4.0, 12.0][flop];
        ((a * 31 + b * 17 + flop * 7) % 29) as f64 / 28.0 * pot * 1.4 - pot * 0.2
    };
    let mut flop_values = FlopValues::new();
    for (flop, entry) in FlopEntry::ALL.into_iter().enumerate() {
        let values = FlopValueTable::from_fn(|sb, bb| table(flop, sb.index(), bb.index()));
        flop_values.insert(entry, values);
    }
    // 클래스, 결정마다 빈도가 제각각이고 0도 섞여 있다.
    let strategy = PreflopStrategy {
        frequencies: WAYS
            .iter()
            .enumerate()
            .map(|(d, &(_, _, actions, _, _))| {
                let weight = |k: usize, c: usize| ((c * 7 + d * 3 + k * 5) % 11) as f64;
                let total = |c| (0..actions).map(|k| weight(k, c)).sum::<f64>();
                (0..actions)
                    .map(|k| std::array::from_fn(|c| weight(k, c) / total(c)))
                    .collect()
            })
            .collect(),
    };
    let plans = |player: PreflopPlayer| -> Vec<Plan> {
        (0..CLASSES)
            .map(|class| {
                let mut plan = [[0.0; 4]; 5];
                for (d, &(actor, own, actions, _, _)) in WAYS.iter().enumerate() {
                    if actor == player {
                        for (k, slot) in plan[own][..actions].iter_mut().enumerate() {
                            *slot = strategy.frequencies[d][k][class];
                        }
                    }
                }
                plan
            })
            .collect()
    };
    let (sb_plans, bb_plans) = (plans(PreflopPlayer::Sb), plans(PreflopPlayer::Bb));

    // SB가 처음부터 끝까지 미리 정해 두는 순수 전략 전부.
    let mut sb_pure = vec![[pure(0); 5], [pure(3); 5]];
    // SB의 첫 행동마다 BB의 순수 전략 전부. SB가 무엇을 할지는 BB가 고르지 못하므로 따로 고른다.
    let mut bb_pure = [vec![[pure(0); 5]], vec![], vec![], vec![]];
    for versus_raise in 0..3 {
        for versus_all_in in 0..2 {
            let limp = [
                pure(1),
                pure(versus_raise),
                pure(versus_all_in),
                pure(0),
                pure(0),
            ];
            let raise = [
                pure(2),
                pure(0),
                pure(0),
                pure(versus_raise),
                pure(versus_all_in),
            ];
            sb_pure.extend([limp, raise]);
        }
    }
    for versus_all_in in 0..2 {
        for first in 0..4 {
            let answer = pure(versus_all_in);
            if first < 3 {
                bb_pure[1].push([pure(first), answer, pure(0), pure(0), pure(0)]);
            }
            bb_pure[2].push([pure(0), pure(0), pure(first), answer, pure(0)]);
        }
        bb_pure[3].push([pure(0), pure(0), pure(0), pure(0), pure(versus_all_in)]);
    }

    let equity: Vec<f64> = HandClass::all()
        .flat_map(|a| HandClass::all().map(move |b| all_in_matchup(a, b).equity()))
        .collect();
    let combos: Vec<(Combo, usize)> = (0..Combo::COUNT)
        .map(|index| Combo::from_index(index).unwrap())
        .map(|combo| (combo, HandClass::from(combo).index()))
        .collect();
    let mut sb_total = 0.0;
    let mut sb_best = vec![vec![0.0; sb_pure.len()]; CLASSES];
    let mut bb_best = vec![bb_pure.each_ref().map(|plans| vec![0.0; plans.len()]); CLASSES];
    // 결정, 클래스마다 상대가 그 결정까지 온 확률의 합, 행동별 손익의 합, 둘 다 온 확률의 합.
    let mut actions = vec![vec![(0.0, [0.0; 4], 0.0); CLASSES]; WAYS.len()];

    for &(x, a) in &combos {
        for &(y, b) in &combos {
            if y.overlaps(x.cards().into_iter().collect()) {
                continue;
            }
            let win = equity[a * CLASSES + b];
            let pay = Payoffs {
                limp_check: table(0, a, b) - 1.0,
                limp_raise_call: table(1, a, b) - 3.0,
                raise_call: table(2, a, b) - 2.0,
                three_bet_call: table(3, a, b) - 6.0,
                showdown: win * stack - (1.0 - win) * stack,
            };
            let (sb, bb) = (&sb_plans[a], &bb_plans[b]);
            sb_total += sb_profit(sb, bb, &pay);
            for (sum, plan) in sb_best[a].iter_mut().zip(&sb_pure) {
                *sum += sb_profit(plan, bb, &pay);
            }
            for (first, (sums, plans)) in bb_best[b].iter_mut().zip(&bb_pure).enumerate() {
                let (_, sb) = along(sb, [&[(0, 0)], &[(0, 1)], &[(0, 2)], &[(0, 3)]][first]);
                for (sum, plan) in sums.iter_mut().zip(plans) {
                    *sum -= sb_profit(&sb, plan, &pay);
                }
            }
            for (sums, &(player, own, width, sb_way, bb_way)) in actions.iter_mut().zip(&WAYS) {
                let (sb_reach, sb_along) = along(sb, sb_way);
                let (bb_reach, bb_along) = along(bb, bb_way);
                let (class, opponent_reach) = match player {
                    PreflopPlayer::Sb => (a, bb_reach),
                    PreflopPlayer::Bb => (b, sb_reach),
                };
                let sums = &mut sums[class];
                sums.0 += opponent_reach;
                sums.2 += sb_reach * bb_reach;
                for (action, sum) in sums.1[..width].iter_mut().enumerate() {
                    *sum += match player {
                        PreflopPlayer::Sb => {
                            sb_profit(&forced(sb, sb_way, own, action), &bb_along, &pay)
                        }
                        PreflopPlayer::Bb => {
                            -sb_profit(&sb_along, &forced(bb, bb_way, own, action), &pay)
                        }
                    };
                }
            }
        }
    }

    let result = game.evaluate(&flop_values, &strategy).unwrap();
    let max = |sums: &Vec<f64>| sums.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let sb_best: f64 = sb_best.iter().map(max).sum::<f64>() / PAIRS;
    let bb_best: f64 = bb_best.iter().flatten().map(max).sum::<f64>() / PAIRS;
    assert_close(result.sb_average_ev, sb_total / PAIRS, 1e-9);
    assert_close(result.bb_average_ev, -sb_total / PAIRS, 1e-9);
    assert_close(result.sb_best_response_ev, sb_best, 1e-9);
    assert_close(result.bb_best_response_ev, bb_best, 1e-9);
    assert_close(result.exploitability, (sb_best + bb_best) / 2.0 / 1.5, 1e-9);
    for (d, (decision, sums)) in result.decisions.iter().zip(&actions).enumerate() {
        for (class, &(opponent_reach, evs, both)) in sums.iter().enumerate() {
            assert_close(decision.class_reach[class], both / PAIRS, 1e-12);
            for (action, evs_of_action) in decision.action_evs.iter().enumerate() {
                let expected = evs[action] / opponent_reach;
                let actual = evs_of_action[class].unwrap();
                assert!(
                    (actual - expected).abs() <= 1e-9,
                    "{} {class} {action}: {actual} != {expected}",
                    PATHS[d]
                );
            }
        }
    }
}

#[test]
fn all_in_or_fold_gives_the_push_fold_solution() {
    for stack in [5.0, 10.0, 15.0, 20.0, 25.0, 40.0] {
        let config = PushFoldConfig {
            starting_stack: stack,
            ..PushFoldConfig::default()
        };
        let expected = solve_push_fold(&config).unwrap();
        let game = PreflopGame::new(stack, &PreflopActions::all_in_or_fold()).unwrap();
        let solution = game
            .solve(
                &FlopValues::new(),
                &PreflopSolveConfig {
                    target_exploitability: config.target_exploitability,
                    max_iterations: config.max_iterations,
                },
            )
            .unwrap();
        assert_eq!(solution.iterations, expected.iterations, "{stack}bb");
        let (values, expected_values) = (&solution.values, &expected.values);
        assert_close(values.sb_average_ev, expected_values.sb_average_ev, 1e-9);
        assert_close(values.exploitability, expected_values.exploitability, 1e-9);
        let [sb, bb] = [0, 1].map(|d| &values.decisions[d].action_evs);
        let [all_in, call] = [0, 1].map(|d| &solution.strategy.frequencies[d][1]);
        for class in 0..CLASSES {
            assert_close(sb[0][class].unwrap(), -0.5, 1e-9);
            assert_close(bb[0][class].unwrap(), -1.0, 1e-9);
            assert_close(
                sb[1][class].unwrap(),
                expected_values.all_in_ev[class],
                1e-9,
            );
            let ev = expected_values.call_ev[class].unwrap();
            assert_close(bb[1][class].unwrap(), ev, 1e-9);
            for (actual, expected) in [
                (all_in[class], expected.strategy.all_in[class]),
                (call[class], expected.strategy.call[class]),
            ] {
                assert_eq!(actual >= 0.5, expected >= 0.5, "{stack}bb {class}");
                assert_close(actual, expected, 1e-6);
            }
        }
    }
}

#[test]
fn every_stack_is_solved_to_the_target() {
    for stack in [10.0, 15.0, 25.0, 40.0] {
        let game = game(stack);
        let flop_values = game
            .equity_flop_values(PreflopGame::DEFAULT_OOP_FACTOR)
            .unwrap();
        let config = PreflopSolveConfig::default();
        assert!(config.target_exploitability <= 0.0005);
        let solution = game.solve(&flop_values, &config).unwrap();
        let values = &solution.values;
        assert!(
            (-1e-12..=config.target_exploitability).contains(&values.exploitability),
            "{stack}bb: {}",
            values.exploitability
        );
        assert_close(values.sb_average_ev + values.bb_average_ev, 0.0, 1e-12);
        // 결과의 값은 모두 돌려준 평균 전략에서 나온 것이다.
        let evaluated = game.evaluate(&flop_values, &solution.strategy).unwrap();
        assert_eq!(evaluated, *values, "{stack}bb");

        // 도달 확률은 앞뒤가 맞아야 한다. 플랍에 이르거나, 폴드하거나, 올인을 콜하며 끝난다.
        let mut ends: f64 = values.flops.iter().map(|flop| flop.reach).sum();
        for (decision, values) in game.decisions().iter().zip(&values.decisions) {
            let after_all_in = decision.path.ends_with("allin");
            for (action, frequency) in decision.actions.iter().zip(&values.average_frequencies) {
                let name = action.to_string();
                if name == "fold" || (name == "call" && after_all_in) {
                    ends += values.reach * frequency;
                }
            }
        }
        assert_close(ends, 1.0, 1e-12);
    }
}

/// 모든 결정에서 빈도가 `exp(EV / temperature)`에 비례한다.
#[test]
fn the_smoothed_solution_mixes_actions_by_their_ev() {
    let temperature = 0.02;
    let game = game(25.0);
    let values = game.equity_flop_values(0.85).unwrap();
    let solution = game.solve_smoothed(&values, temperature).unwrap();
    for (decision, frequencies) in solution
        .values
        .decisions
        .iter()
        .zip(&solution.strategy.frequencies)
    {
        let evs = &decision.action_evs;
        let mut off = 0.0;
        for class in 0..CLASSES {
            let ev = |action: usize| evs[action][class].unwrap();
            let best = (0..evs.len()).map(ev).fold(f64::NEG_INFINITY, f64::max);
            let weights: Vec<f64> = (0..evs.len())
                .map(|action| ((ev(action) - best) / temperature).exp())
                .collect();
            let total: f64 = weights.iter().sum();
            for (weight, frequencies) in weights.iter().zip(frequencies) {
                let gap = (weight / total - frequencies[class]).abs();
                off += decision.class_reach[class] * gap;
            }
        }
        assert!(off / decision.reach < 1.1e-4, "{}", off / decision.reach);
    }
}

/// 덜 다듬을수록 균형에 가까워져 덜 공략당한다.
#[test]
fn less_smoothing_is_closer_to_the_equilibrium() {
    let game = game(15.0);
    let values = game.equity_flop_values(0.85).unwrap();
    let exact = game.solve(&values, &target(1e-6)).unwrap().values;
    let mut previous = f64::INFINITY;
    for temperature in [0.04, 0.02, 0.01] {
        let smoothed = game.solve_smoothed(&values, temperature).unwrap().values;
        assert!(smoothed.exploitability < previous, "{temperature}");
        assert!(smoothed.exploitability * 1.5 < temperature, "{temperature}");
        assert_close(smoothed.sb_average_ev, exact.sb_average_ev, temperature);
        previous = smoothed.exploitability;
    }
}

/// 올인과 폴드만 허용하면, 정답표와 비교한 규칙(`docs/phase3-verification.md`)으로 올인·폴드 풀이와
/// 같은 답이 나온다. 더 자주 하는 행동이 같거나, 다르면 두 행동의 EV 차이가 0.01bb 이하다. EV는
/// 다듬은 전략끼리와 올인·폴드 풀이의 값으로 각각 잰다.
#[test]
fn smoothed_all_in_or_fold_agrees_with_the_push_fold_solution() {
    for stack in [10.0, 15.0, 25.0, 40.0] {
        let config = PushFoldConfig {
            starting_stack: stack,
            ..PushFoldConfig::default()
        };
        let exact = solve_push_fold(&config).unwrap();
        let game = PreflopGame::new(stack, &PreflopActions::all_in_or_fold()).unwrap();
        let temperature = IterationConfig::default().temperature;
        let solution = game
            .solve_smoothed(&FlopValues::new(), temperature)
            .unwrap();
        for class in 0..CLASSES {
            let all_in_gap = exact.values.all_in_ev[class] - -0.5;
            let call_gap = exact.values.call_ev[class].unwrap() - -1.0;
            for (d, frequency, exact_gap) in [
                (0, exact.strategy.all_in[class], all_in_gap),
                (1, exact.strategy.call[class], call_gap),
            ] {
                if (solution.strategy.frequencies[d][1][class] >= 0.5) == (frequency >= 0.5) {
                    continue;
                }
                let evs = &solution.values.decisions[d].action_evs;
                let gap = evs[1][class].unwrap() - evs[0][class].unwrap();
                assert!(gap.abs() <= 0.01, "{stack}bb {d} {class}: {gap}");
                assert!(
                    exact_gap.abs() <= 0.01,
                    "{stack}bb {d} {class}: {exact_gap}"
                );
            }
        }
    }
}

#[test]
fn a_strategy_can_be_measured_against_another_value_table() {
    let game = game(25.0);
    let [solved_with, other] = [0.85, 0.7].map(|r| game.equity_flop_values(r).unwrap());
    let strategy = game.solve(&solved_with, &target(1e-4)).unwrap().strategy;
    let there = game.evaluate(&other, &strategy).unwrap();
    // 그 표에서 따로 푼 전략보다 약점이 크다.
    assert!(there.exploitability > 1e-3, "{}", there.exploitability);
    assert_close(there.sb_average_ev + there.bb_average_ev, 0.0, 1e-12);
}

#[test]
fn equity_values_split_the_pot_against_the_big_blind() {
    let game = game(25.0);
    let class = |text: &str| text.parse::<HandClass>().unwrap();
    let values = game.equity_flop_values(0.85).unwrap();
    let limped = values.get(FlopEntry::LimpCheck).unwrap();
    // 같은 클래스끼리는 에퀴티가 절반이다. BB의 몫은 2 × 0.425 / (0.425 + 0.5) = 34/37이다.
    let same = limped.sb_value(class("AKs"), class("AKs"));
    assert_close(same, 2.0 - 34.0 / 37.0, 1e-12);
    // AA 대 KK에서 AA의 에퀴티는 약 81.95%다. 팟은 12bb다.
    // BB가 KK이면 BB의 몫은 12 × 0.85×0.1805 / (0.85×0.1805 + 0.8195).
    let reraised = values.get(FlopEntry::ThreeBetCall).unwrap();
    let share = 12.0 * 0.85 * 0.1805 / (0.85 * 0.1805 + 0.8195);
    let value = reraised.sb_value(class("AA"), class("KK"));
    assert_close(value, 12.0 - share, 2e-3);

    // 보정이 없으면 두 사람이 자리를 바꿔도 몫이 같다.
    let even = game.equity_flop_values(1.0).unwrap();
    let even = even.get(FlopEntry::RaiseCall).unwrap();
    let (a, b) = (class("QJs"), class("77"));
    assert_close(even.sb_value(a, b) + even.sb_value(b, a), 4.0, 1e-12);
}

#[test]
fn solving_stops_at_the_iteration_limit() {
    let game = game(10.0);
    let flop_values = game.equity_flop_values(0.85).unwrap();
    let config = PreflopSolveConfig {
        target_exploitability: 0.0,
        max_iterations: 7,
    };
    let solution = game.solve(&flop_values, &config).unwrap();
    // 목표에 못 미쳐도 그때까지의 결과와 실제 exploitability를 돌려준다.
    assert_eq!(solution.iterations, 7);
    assert!(solution.values.exploitability > 0.0);
}

#[test]
fn bad_input_is_rejected() {
    let actions = PreflopActions::default;
    for stack in [0.999, -5.0, 1e10, f64::NAN] {
        let error = PreflopGame::new(stack, &actions()).err().unwrap();
        assert!(matches!(error, PreflopError::InvalidStartingStack(_)));
        assert!(error.to_string().contains("1bb 이상"), "{error}");
    }
    for actions in [
        PreflopActions {
            open_raise: Some(1.0),
            ..actions()
        },
        PreflopActions {
            limp_raise: Some(f64::NAN),
            ..actions()
        },
        PreflopActions {
            open_raise: Some(6.0),
            ..actions()
        },
    ] {
        let error = PreflopGame::new(25.0, &actions).err().unwrap();
        assert!(matches!(error, PreflopError::InvalidRaiseSize { .. }));
    }

    let game = game(10.0);
    for factor in [0.0, -1.0, f64::INFINITY, f64::NAN] {
        let error = game.equity_flop_values(factor).unwrap_err();
        assert!(matches!(error, PreflopError::InvalidOopFactor(_)));
    }
    let values = flat_values([1.0; 4]);
    for bad in [-0.1, f64::NAN] {
        let error = game.solve(&values, &target(bad)).unwrap_err();
        assert!(matches!(
            error,
            PreflopError::InvalidTargetExploitability(_)
        ));
    }
    for bad in [0.0, -0.1, f64::INFINITY, f64::NAN] {
        let error = game.solve_smoothed(&values, bad).unwrap_err();
        assert!(matches!(error, PreflopError::InvalidTemperature(_)));
    }
    let config = PreflopSolveConfig {
        max_iterations: 0,
        ..PreflopSolveConfig::default()
    };
    let error = game.solve(&values, &config).unwrap_err();
    assert_eq!(error, PreflopError::ZeroMaxIterations);

    let mut missing = FlopValues::new();
    missing.insert(FlopEntry::LimpCheck, FlopValueTable::from_fn(|_, _| 1.0));
    let error = game.solve(&missing, &target(0.1)).unwrap_err();
    assert_eq!(
        error,
        PreflopError::MissingFlopValues(FlopEntry::LimpRaiseCall)
    );
    let mut broken = values.clone();
    let aces = "AA".parse::<HandClass>().unwrap();
    broken.insert(
        FlopEntry::RaiseCall,
        FlopValueTable::from_fn(|_, bb| if bb == aces { f64::NAN } else { 1.0 }),
    );
    let error = game.solve(&broken, &target(0.1)).unwrap_err();
    assert!(error.to_string().contains("BB AA"), "{error}");

    let good = game.solve(&values, &target(0.1)).unwrap().strategy;
    let mut short = good.clone();
    short.frequencies.pop();
    let error = game.evaluate(&values, &short).unwrap_err();
    assert_eq!(error, PreflopError::StrategyShapeMismatch);
    // 범위를 벗어나거나, 더해서 1이 아니다.
    for frequencies in [[1.5, -0.5, 0.0], [0.5, 0.4, 0.0], [f64::NAN, 0.5, 0.5]] {
        let mut bad = good.clone();
        for (action, frequency) in bad.frequencies[1].iter_mut().zip(frequencies) {
            action[aces.index()] = frequency;
        }
        let error = game.evaluate(&values, &bad).unwrap_err();
        assert!(error.to_string().contains("'limp'"), "{error}");
        assert!(error.to_string().contains("AA"), "{error}");
    }
}
