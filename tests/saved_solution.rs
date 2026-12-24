//! 플랍과 턴만 남긴 해답([`SavedSolution`])의 테스트.

use gto_solver::{
    BetSize, BetTree, ComboStrategy, NodeDetails, PathError, Player, Range, SavedNodeError,
    SavedSolution, Solution, SpotConfig, parse_cards, solve,
};

/// 금방 풀리면서 투톤 보드라 수트만 다른 턴 카드가 묶이는 스팟.
fn config() -> SpotConfig {
    SpotConfig {
        board: parse_cards("Ks7s2c").unwrap(),
        oop_range: "QQ-99,77,AsQs,AhQh,KJs,QJs,T9s,98s,A5s:0.5"
            .parse()
            .unwrap(),
        ip_range: "AA-JJ,22,AKs,KQs,QTs,JTs,87s,A4s:0.25".parse().unwrap(),
        starting_pot: 5.5,
        effective_stack: 22.5,
        previous_aggressor: Some(Player::Ip),
        bet_tree: BetTree {
            flop: vec![BetSize::Pot(0.5)],
            turn: vec![BetSize::Pot(0.75)],
            river: vec![BetSize::Pot(0.75), BetSize::AllIn],
            ..BetTree::default()
        },
        target_exploitability: 0.0005,
        max_iterations: 3_000,
        ..SpotConfig::default()
    }
}

const PATHS: [&str; 6] = [
    "",
    "check",
    "check/bet50",
    "check/bet50/call/turn:Qs",
    "check/bet50/call/turn:Qh/check/bet75",
    "check/check/turn:3d/bet75",
];
const RIVERS: [&str; 4] = [
    "check/check/turn:3d/check/check/river:Ah",
    "check/bet50/call/turn:Qs/check/check/river:2d",
    "check/bet50/call/turn:Qh/check/bet75/call/river:8s",
    "check/check/turn:3d/bet75/call/river:Jh/check",
];

fn round_trip(solution: &Solution) -> SavedSolution {
    SavedSolution::from_bytes(&SavedSolution::new(solution).to_bytes()).unwrap()
}

/// 콤보마다 가장 큰 차이. 빈도, EV, 행동마다의 EV, 에퀴티, 도달 확률 순이다.
fn widest(a: &NodeDetails, b: &NodeDetails) -> [f32; 5] {
    let (x, y) = (&a.strategy, &b.strategy);
    assert_eq!((x.player, &x.actions), (y.player, &y.actions));
    assert_eq!(x.average_frequencies.len(), y.average_frequencies.len());
    assert_eq!(x.combos.len(), y.combos.len());
    assert_eq!(a.action_evs.len(), b.action_evs.len());
    let mut widest = [0.0f32; 5];
    let gap = |a: Option<f32>, b: Option<f32>| {
        assert_eq!(a.is_some(), b.is_some());
        a.zip(b).map_or(0.0, |(a, b)| (a - b).abs())
    };
    for (i, (x, y)) in x.combos.iter().zip(&y.combos).enumerate() {
        assert_eq!((x.combo, x.weight), (y.combo, y.weight));
        let frequencies = x.frequencies.iter().zip(&y.frequencies);
        let evs = a.action_evs[i].iter().zip(&b.action_evs[i]);
        for (slot, value) in widest.iter_mut().zip([
            frequencies.map(|(x, y)| (x - y).abs()).fold(0.0, f32::max),
            gap(x.ev, y.ev),
            evs.map(|(&x, &y)| gap(x, y)).fold(0.0, f32::max),
            gap(x.equity, y.equity),
            (x.reach - y.reach).abs(),
        ]) {
            *slot = slot.max(value);
        }
    }
    widest
}

#[test]
fn flop_and_turn_nodes_survive_saving() {
    let solution = solve(&config()).unwrap();
    let mut saved = round_trip(&solution);
    assert_eq!(saved.exploitability(), solution.exploitability());
    assert_eq!(saved.iterations(), solution.iterations());
    for path in PATHS {
        let expected = solution.details_at(path).unwrap();
        let actual = saved.node_at(path).unwrap();
        assert_eq!(
            actual.strategy.average_frequencies,
            expected.strategy.average_frequencies
        );
        let [frequency, ev, action_ev, equity, reach] = widest(&actual, &expected);
        assert!(frequency < 1.0 / 255.0, "{path}: {frequency}");
        assert!(ev < 0.05, "{path}: {ev}");
        assert!(action_ev < 0.001, "{path}: {action_ev}");
        assert!(equity < 0.0001, "{path}: {equity}");
        assert!(reach < 0.02, "{path}: {reach}");
        for combo in &actual.strategy.combos {
            let sum: f32 = combo.frequencies.iter().sum();
            assert!((sum - 1.0).abs() < 1e-6, "{path} {}: {sum}", combo.combo);
        }
    }
}

/// 다시 푼 리버는, 저장하기 전의 풀이에서 나온 레인지로 그 리버만 아주 정밀하게 푼 답과 같다. 함께 푼
/// 리버는 드물게 오는 곳에서 덜 수렴해 있어 기준으로 쓰지 않는다.
#[test]
fn rivers_are_solved_again_from_the_saved_ranges() {
    let config = config();
    let solution = solve(&config).unwrap();
    let mut saved = round_trip(&solution);
    // 리버까지의 경로와, 거기까지 한 명이 낸 칩, 턴에서 마지막으로 벳한 플레이어.
    for (path, paid, aggressor) in [
        ("check/check/turn:3d/check/check/river:Ah", 0.0, None),
        ("check/bet50/call/turn:Qs/check/check/river:2d", 2.75, None),
        (
            "check/bet50/call/turn:Qh/check/bet75/call/river:8s",
            2.75 + 0.75 * 11.0,
            Some(Player::Ip),
        ),
    ] {
        let range = |node: &str| {
            let combos = solution.node_at(node).unwrap().combos;
            let most = combos.iter().map(|combo| combo.reach).fold(0.0, f32::max);
            let entry = |c: &ComboStrategy| format!("{}:{}", c.combo, c.reach / most);
            let combos: Vec<String> = combos.iter().map(entry).collect();
            combos.join(",").parse::<Range>().unwrap()
        };
        let cards = path.split('/').filter_map(|step| step.split_once(':'));
        let cards: String = cards.map(|(_, card)| card).collect();
        let precise = solve(&SpotConfig {
            board: parse_cards(&format!("Ks7s2c{cards}")).unwrap(),
            oop_range: range(path),
            ip_range: range(&format!("{path}/check")),
            starting_pot: 5.5 + 2.0 * paid,
            effective_stack: 22.5 - paid,
            previous_aggressor: aggressor,
            target_exploitability: 0.00002,
            max_iterations: 100_000,
            ..config.clone()
        })
        .unwrap();
        // IP의 결정은 OOP가 어떻게 섞느냐에 따라 값이 달라지고, 정답인 섞는 방법이 여럿일 수 있다.
        // OOP의 첫 결정만 값을 비교하고, IP의 결정에서는 행동과 콤보만 본다.
        let expected = precise.root();
        let actual = saved.node_at(path).unwrap().strategy;
        assert_eq!(actual.actions, expected.actions, "{path}");
        let (mut gap, mut mean, mut total) = (0.0, 0.0, 0.0);
        for combo in &expected.combos {
            let found = actual.combos.iter().find(|c| c.combo == combo.combo);
            if let (Some(x), Some(y)) = (found.unwrap().ev, combo.ev) {
                gap += combo.reach * (x - y).abs();
                mean += combo.reach * (x - y);
                total += combo.reach;
            }
        }
        let pot = (5.5 + 2.0 * paid) as f32;
        assert!(
            (mean / total).abs() < 0.01 * pot,
            "{path}: {}",
            mean / total
        );
        assert!(gap / total < 0.03 * pot, "{path}: {}", gap / total);

        let after = format!("{path}/check");
        let actual = saved.node_at(&after).unwrap().strategy;
        let expected = solution.node_at(&after).unwrap();
        assert_eq!(actual.actions, expected.actions, "{after}");
        assert_eq!(actual.combos.len(), expected.combos.len(), "{after}");
        for (a, b) in actual.combos.iter().zip(&expected.combos) {
            assert_eq!((a.combo, a.weight), (b.combo, b.weight), "{after}");
            assert!((a.reach - b.reach).abs() < 0.03, "{after} {}", a.combo);
        }
    }
}

/// 노드의 EV는 행동마다의 EV를 빈도로 평균한 값이고, 폴드의 EV는 0이다.
#[test]
fn action_evs_average_to_the_node_ev() {
    let solution = solve(&config()).unwrap();
    let mut mixed = 0;
    for path in PATHS.iter().chain(&RIVERS) {
        let node = solution.details_at(path).unwrap();
        assert_eq!(node.strategy, solution.node_at(path).unwrap());
        for (combo, evs) in node.strategy.combos.iter().zip(&node.action_evs) {
            let Some(ev) = combo.ev else {
                assert!(evs.iter().all(Option::is_none));
                continue;
            };
            let evs: Vec<f32> = evs.iter().map(|ev| ev.unwrap()).collect();
            let average: f32 = combo
                .frequencies
                .iter()
                .zip(&evs)
                .map(|(f, ev)| f * ev)
                .sum();
            assert!(
                (average - ev).abs() < 1e-3,
                "{path} {}: {average} {ev}",
                combo.combo
            );
            mixed += u32::from(evs.iter().any(|other| (other - ev).abs() > 0.1));
            for (action, ev) in node.strategy.actions.iter().zip(&evs) {
                if action.to_string() == "fold" {
                    assert!(ev.abs() < 1e-6, "{path} {}: {ev}", combo.combo);
                }
            }
        }
    }
    assert!(
        mixed > 100,
        "행동마다 EV가 다른 콤보가 있어야 한다: {mixed}"
    );
}

#[test]
fn turn_and_river_spots_can_be_saved() {
    let turn = SpotConfig {
        board: parse_cards("Ks7s2c3d").unwrap(),
        ..config()
    };
    let solution = solve(&turn).unwrap();
    let mut saved = round_trip(&solution);
    for path in ["", "check", "check/bet75"] {
        let gaps = widest(
            &saved.node_at(path).unwrap(),
            &solution.details_at(path).unwrap(),
        );
        assert!(gaps[0] < 1.0 / 255.0 && gaps[2] < 0.001, "{path}: {gaps:?}");
    }
    assert!(saved.node_at("check/check/river:Ah/check").is_ok());

    let river = SpotConfig {
        board: parse_cards("Ks7s2c3dAh").unwrap(),
        target_exploitability: 0.0002,
        ..config()
    };
    let solution = solve(&river).unwrap();
    let mut saved = round_trip(&solution);
    for path in ["", "check", "check/bet75"] {
        let gaps = widest(
            &saved.node_at(path).unwrap(),
            &solution.details_at(path).unwrap(),
        );
        assert!(gaps[1] < 0.001, "{path}: {gaps:?}");
    }
}

#[test]
fn wrong_paths_get_the_same_errors() {
    let solution = solve(&SpotConfig {
        max_iterations: 10,
        ..config()
    })
    .unwrap();
    let mut saved = round_trip(&solution);
    for path in [
        "bet50",
        "check/bet33",
        "check/check",
        "check/check/turn:Ks",
        "check/bet50/fold",
        "check/bet50/fold/check",
        "check/check/turn:3d/check/check/river:3d",
        "check/check/turn:3d/check/check/river:Ah/fold",
    ] {
        let expected: PathError = solution.node_at(path).unwrap_err();
        assert_eq!(
            saved.node_at(path).unwrap_err(),
            SavedNodeError::Path(expected),
            "{path}"
        );
    }
}

#[test]
fn damaged_files_are_refused() {
    let solution = solve(&SpotConfig {
        max_iterations: 10,
        ..config()
    })
    .unwrap();
    let saved = SavedSolution::new(&solution);
    let bytes = saved.to_bytes();
    assert!(SavedSolution::from_bytes(&bytes).is_some());
    assert!(SavedSolution::from_bytes(&[]).is_none());
    assert!(SavedSolution::from_bytes(&bytes[..bytes.len() - 1]).is_none());
    for at in [0, 25, bytes.len() / 2, bytes.len() - 1] {
        let mut broken = bytes.clone();
        broken[at] ^= 1;
        assert!(SavedSolution::from_bytes(&broken).is_none(), "{at}");
    }
    let config = SavedSolution::from_bytes(&bytes).unwrap().config().clone();
    assert_eq!(
        &config,
        &SpotConfig {
            threads: 0,
            ..saved.config().clone()
        }
    );
}
