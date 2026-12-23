//! 경계 1(스팟 풀이 공개 인터페이스)의 멀티스레드 풀이 테스트.

use gto_solver::{BetSize, BetTree, NodeStrategy, Solution, SpotConfig, parse_cards, solve};

/// 플랍, 턴, 리버에 벳이 하나씩 있고 올인 뒤의 런아웃도 생기는 작은 플랍 스팟.
fn flop_spot(threads: usize) -> SpotConfig {
    SpotConfig {
        board: parse_cards("Ks7d2c").unwrap(),
        oop_range: "AsKh,7h7s,QhJh:0.5,9s8s,AcAd".parse().unwrap(),
        ip_range: "KdQd,AhQh,8h8d:0.6,6c5c,2h2s".parse().unwrap(),
        starting_pot: 100.0,
        effective_stack: 150.0,
        bet_tree: BetTree {
            flop: vec![BetSize::Pot(0.75)],
            turn: vec![BetSize::AllIn],
            river: vec![BetSize::Pot(0.5)],
            raise_cap: 0,
            ..BetTree::default()
        },
        max_iterations: 3,
        threads,
        ..SpotConfig::default()
    }
}

fn nodes(solution: &Solution) -> Vec<NodeStrategy> {
    [
        "",
        "check",
        "bet75/call/turn:3h",
        "check/check/turn:As/check/check/river:2d",
    ]
    .map(|path| solution.node_at(path).unwrap())
    .into()
}

/// 합하는 순서를 고정했으므로 허용 오차 없이 같아야 한다.
#[track_caller]
fn assert_same(a: &SpotConfig, b: &SpotConfig) {
    let (a, b) = (solve(a).unwrap(), solve(b).unwrap());
    assert_eq!(a.exploitability(), b.exploitability());
    assert_eq!(nodes(&a), nodes(&b));
}

#[test]
fn one_thread_and_many_threads_give_the_same_result() {
    assert_same(&flop_spot(1), &flop_spot(4));
}

#[test]
fn solving_twice_with_many_threads_gives_the_same_result() {
    assert_same(&flop_spot(4), &flop_spot(4));
}

/// 루트 보드 조회까지 포함해 한 스팟을 풀고 확인한 결과.
fn solved(config: &SpotConfig) -> (f64, Vec<NodeStrategy>) {
    let solution = solve(config).unwrap();
    (solution.exploitability(), nodes(&solution))
}

/// 엔진은 임시 배열을 스레드마다 모아 두고 다시 쓴다. 배열 길이가 다른 스팟을 같은 스레드에서
/// 번갈아 풀고 조회해도, 아무것도 풀지 않은 스레드에서 처음 푼 것과 같아야 한다.
#[test]
fn spots_of_different_sizes_in_one_process_do_not_affect_each_other() {
    let narrow = flop_spot(1);
    let wide = SpotConfig {
        oop_range: "22+,AKs,KQs,QJs".parse().unwrap(),
        ip_range: "AQs,AJs,JTs,T9s,88:0.5".parse().unwrap(),
        ..flop_spot(1)
    };
    let alone = |config: &SpotConfig| {
        std::thread::scope(|scope| scope.spawn(|| solved(config)).join().unwrap())
    };
    let (narrow_alone, wide_alone) = (alone(&narrow), alone(&wide));
    for _ in 0..2 {
        assert_eq!(solved(&wide), wide_alone);
        assert_eq!(solved(&narrow), narrow_alone);
    }
}
