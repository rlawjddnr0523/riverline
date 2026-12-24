//! 풀이 전에 노드 수와 예상 메모리를 알 수 있는지 확인한다.

use gto_solver::{BetSize, BetTree, SpotConfig, SpotError, estimate, parse_cards};

/// 100bb 싱글 레이즈드 팟에서 쓸 만한 넓은 레인지.
const WIDE: &str = "22+,A2s+,K9s+,Q9s+,J9s+,T9s,98s,87s,76s,ATo+,KJo+,QJo";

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
    // 턴과 플랍 보드는 수트를 바꾸면 달라지는 것을 써서 묶이는 카드가 없게 한다.
    let turn = estimate(&spot("QhJd8s5c", &[], &[0.5], &[])).unwrap();
    let decisions = 4 + 3 * 48 * 2;
    assert_eq!(turn.decision_nodes, decisions);
    assert_eq!(turn.nodes, decisions + (2 + 3 * 48) + 3);

    // 플랍: 3갈래마다 턴 49장, 턴마다 체크-체크 뒤 리버 48장.
    let flop = estimate(&spot("QhJd8s", &[0.5], &[], &[])).unwrap();
    let decisions = 4 + 3 * 49 * (2 + 48 * 2);
    assert_eq!(flop.decision_nodes, decisions);
    assert_eq!(flop.nodes, decisions + (2 + 3 * 49 * 48) + (3 + 3 * 49));
}

/// AA와 KK는 어느 수트를 바꿔도 그대로라서 플랍이 그대로인 순열만큼 카드가 묶인다.
#[test]
fn cards_that_differ_only_by_suit_are_counted_once() {
    // (플랍, 계산할 턴 카드 수, 계산할 턴·리버 순서쌍 수)
    for (board, turns, runouts) in [
        ("KsKd7c", 37, 1_476),
        ("Ks7s2c", 36, 1_429),
        ("Ks7s2s", 23, 675),
    ] {
        let flop = estimate(&spot(board, &[0.5], &[], &[])).unwrap();
        let decisions = 4 + 3 * 2 * (turns + runouts);
        assert_eq!(flop.decision_nodes, decisions, "{board}");
        assert_eq!(
            flop.nodes,
            decisions + (2 + 3 * runouts) + (3 + 3 * turns),
            "{board}"
        );
    }
}

#[test]
fn a_tree_far_too_big_to_build_is_estimated_without_building_it() {
    let config = SpotConfig {
        bet_tree: BetTree {
            raise_cap: 2,
            ..BetTree::default()
        },
        starting_pot: 5.5,
        effective_stack: 97.5,
        oop_range: WIDE.parse().unwrap(),
        ip_range: WIDE.parse().unwrap(),
        ..spot("Ks7d2c", &[], &[], &[])
    };
    let estimate = estimate(&config).unwrap();
    assert!(estimate.memory_bytes > 6 * 1024 * 1024 * 1024);
}

#[test]
fn only_the_combos_in_a_range_take_memory() {
    let narrow = spot("Ks7d2c", &[0.5], &[0.5], &[0.5]);
    let wide = SpotConfig {
        oop_range: WIDE.parse().unwrap(),
        ip_range: WIDE.parse().unwrap(),
        ..narrow.clone()
    };
    let (narrow, wide) = (estimate(&narrow).unwrap(), estimate(&wide).unwrap());
    assert_eq!(narrow.nodes, wide.nodes);
    // 좁은 레인지에서는 콤보 수와 무관한 노드와 보드 목록이 대부분이다.
    assert!(narrow.memory_bytes * 3 < wide.memory_bytes);
}

#[test]
fn estimate_rejects_the_same_spots_as_solve() {
    let config = spot("QhQd", &[], &[], &[]);
    assert_eq!(estimate(&config), Err(SpotError::BoardSize(2)));
}
