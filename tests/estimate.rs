//! 풀이 전에 노드 수와 예상 메모리를 알 수 있는지 확인한다.

use gto_solver::{BetSize, BetTree, SpotConfig, SpotError, estimate, parse_cards};

/// 벳 크기가 `flop`, `turn`, `river`이고 레이즈가 없는 스팟.
fn spot(board: &str, flop: &[f64], turn: &[f64], river: &[f64]) -> SpotConfig {
    let sizes = |fractions: &[f64]| fractions.iter().map(|&f| BetSize::Pot(f)).collect();
    SpotConfig {
        board: parse_cards(board).unwrap(),
        oop_range: "AA".parse().unwrap(),
        ip_range: "KK".parse().unwrap(),
        starting_pot: 100.0,
        effective_stack: 1000.0,
        bet_tree: BetTree {
            flop: sizes(flop),
            turn: sizes(turn),
            river: sizes(river),
            raise_cap: 0,
            ..BetTree::default()
        },
        ..SpotConfig::default()
    }
}

#[test]
fn nodes_are_counted_over_every_dealt_card() {
    // 리버: OOP 체크/벳, IP 체크/벳, 벳마다 상대의 폴드/콜. 종료 5개.
    let river = estimate(&spot("QhQd8s5c2h", &[], &[], &[0.5])).unwrap();
    assert_eq!((river.decision_nodes, river.nodes), (4, 9));

    // 턴: 벳 4개 지점과 폴드 2개. 리버로 가는 3갈래마다 48장, 리버는 체크-체크뿐이다.
    let turn = estimate(&spot("QhQd8s5c", &[], &[0.5], &[])).unwrap();
    let decisions = 4 + 3 * 48 * 2;
    assert_eq!(turn.decision_nodes, decisions);
    assert_eq!(turn.nodes, decisions + (2 + 3 * 48) + 3);

    // 플랍: 3갈래마다 턴 49장, 턴마다 체크-체크 뒤 리버 48장.
    let flop = estimate(&spot("QhQd8s", &[0.5], &[], &[])).unwrap();
    let decisions = 4 + 3 * 49 * (2 + 48 * 2);
    assert_eq!(flop.decision_nodes, decisions);
    assert_eq!(flop.nodes, decisions + (2 + 3 * 49 * 48) + (3 + 3 * 49));
}

#[test]
fn a_tree_far_too_big_to_build_is_estimated_without_building_it() {
    let config = SpotConfig {
        bet_tree: BetTree::default(),
        starting_pot: 5.5,
        effective_stack: 97.5,
        ..spot("Ks7d2c", &[], &[], &[])
    };
    let estimate = estimate(&config).unwrap();
    // 결정 노드마다 액션별로 콤보 1,326개의 regret과 strategy를 f32로 둔다.
    assert!(estimate.memory_bytes > estimate.decision_nodes * 2 * 2 * 1326 * 4);
    assert!(estimate.memory_bytes > 6 * 1024 * 1024 * 1024);
}

#[test]
fn estimate_rejects_the_same_spots_as_solve() {
    let config = spot("QhQd", &[], &[], &[]);
    assert_eq!(estimate(&config), Err(SpotError::BoardSize(2)));
}
