//! 경계 1(스팟 풀이 공개 인터페이스)의 노드 결과(EV, 에퀴티, 평균 빈도) 테스트.

use gto_solver::{
    Action, BetSize, BetTree, Card, CardSet, Combo, ComboStrategy, NodeStrategy, SpotConfig,
    evaluate, parse_cards, solve,
};

fn spot(board: &str, oop: &str, ip: &str, bet_tree: BetTree) -> SpotConfig {
    SpotConfig {
        board: parse_cards(board).unwrap(),
        oop_range: oop.parse().unwrap(),
        ip_range: ip.parse().unwrap(),
        starting_pot: 100.0,
        effective_stack: 1000.0,
        bet_tree,
        target_exploitability: 0.0001,
        max_iterations: 2_000,
        ..SpotConfig::default()
    }
}

/// 모든 스트리트에서 체크만 하는 벳 트리.
fn check_only() -> BetTree {
    BetTree {
        flop: Vec::new(),
        turn: Vec::new(),
        river: Vec::new(),
        ..BetTree::default()
    }
}

/// 리버에 팟 크기 벳 하나만 있는 벳 트리.
fn pot_bet() -> BetTree {
    BetTree {
        river: vec![BetSize::Pot(1.0)],
        raise_cap: 0,
        ..BetTree::default()
    }
}

// 너츠(88)와 블러프(76s), 블러프 캐처(AA)의 리버 장난감 스팟. 팟 크기 벳이면 콜 빈도는 1/2,
// 벳하는 레인지의 블러프 비율은 1/3이다.
fn toy() -> SpotConfig {
    spot("QhQd8s5c2h", "88,76s", "AA", pot_bet())
}

fn holds(combo: &ComboStrategy, rank: char) -> bool {
    combo.combo.to_string().starts_with(rank)
}

#[track_caller]
fn assert_close(actual: Option<f32>, expected: f64, tolerance: f64, what: &str) {
    let actual = f64::from(actual.unwrap_or_else(|| panic!("{what}: 값이 없다")));
    assert!(
        (actual - expected).abs() <= tolerance,
        "{what}: {actual}, 정답 {expected}"
    );
}

#[test]
fn toy_spot_ev_and_equity_match_the_formulas() {
    let solution = solve(&toy()).unwrap();

    let betting = solution.root();
    for combo in &betting.combos {
        if holds(combo, '8') {
            // 팟 100에 더해 절반의 콜로 100을 더 받는다.
            assert_close(combo.ev, 150.0, 1.0, "너츠 EV");
            assert_close(combo.equity, 1.0, 1e-6, "너츠 에퀴티");
        } else {
            assert_close(combo.ev, 0.0, 1.0, "블러프 EV");
            assert_close(combo.equity, 0.0, 1e-6, "블러프 에퀴티");
        }
    }

    // 벳을 받은 블러프 캐처는 콜과 폴드가 같아야 하므로 EV가 0이고, 블러프를 잡을 때만 이긴다.
    let facing = solution.node_at("bet100").unwrap();
    for combo in &facing.combos {
        assert_close(combo.ev, 0.0, 1.0, "블러프 캐처 EV");
        assert_close(combo.equity, 1.0 / 3.0, 0.01, "블러프 캐처 에퀴티");
    }
}

/// 콤보마다 겹치지 않는 상대 콤보 수로 가중한 에퀴티의 평균.
fn range_equity(node: &NodeStrategy, opponent: &[Combo]) -> f64 {
    let (mut sum, mut total) = (0.0, 0.0);
    for combo in &node.combos {
        let cards: CardSet = combo.combo.cards().into_iter().collect();
        let matchups = opponent.iter().filter(|o| !o.overlaps(cards)).count();
        let weight = f64::from(combo.reach) * matchups as f64;
        sum += weight * f64::from(combo.equity.unwrap());
        total += weight;
    }
    sum / total
}

#[test]
fn identical_ranges_split_the_equity_and_the_pot() {
    let range = "AA,KK,QQ,76s";
    for board in ["Ks8d5c3h2s", "Ks8d5c3h", "Ks8d5c"] {
        let solution = solve(&spot(board, range, range, check_only())).unwrap();
        let node = solution.root();
        let combos: Vec<Combo> = node.combos.iter().map(|c| c.combo).collect();

        let equity = range_equity(&node, &combos);
        assert!((equity - 0.5).abs() < 1e-6, "{board}: {equity}");
        // 더 걸 수 없으면 EV는 에퀴티만큼의 팟이다.
        for combo in &node.combos {
            let equity = f64::from(combo.equity.unwrap());
            assert_close(combo.ev, equity * 100.0, 0.01, board);
        }
    }
}

#[test]
fn flop_equity_counts_every_turn_and_river() {
    let board = parse_cards("7c2d9h").unwrap();
    let solution = solve(&spot("7c2d9h", "AsKs", "QhQd", check_only())).unwrap();
    let combo = &solution.root().combos[0];

    // 상대의 두 장까지 뺀 45장에서 턴과 리버를 모두 깔아 직접 센다.
    let held = ["As", "Ks", "Qh", "Qd"].map(|c| c.parse::<Card>().unwrap());
    let deck: Vec<Card> = (0..52)
        .filter_map(Card::from_index)
        .filter(|c| !board.contains(c) && !held.contains(c))
        .collect();
    let (mut won, mut runouts) = (0.0, 0.0);
    for (i, &turn) in deck.iter().enumerate() {
        for &river in &deck[i + 1..] {
            let rank = |hole: &[Card]| {
                evaluate(
                    board
                        .iter()
                        .chain(hole)
                        .chain(&[turn, river])
                        .copied()
                        .collect(),
                )
            };
            runouts += 1.0;
            won += match rank(&held[..2]).cmp(&rank(&held[2..])) {
                std::cmp::Ordering::Greater => 1.0,
                std::cmp::Ordering::Equal => 0.5,
                std::cmp::Ordering::Less => 0.0,
            };
        }
    }
    assert_close(combo.equity, won / runouts, 1e-6, "플랍 에퀴티");
}

#[test]
fn average_frequencies_weigh_combos_by_how_often_they_arrive() {
    let solution = solve(&toy()).unwrap();

    // 겹치는 카드가 없어 콤보마다 무게가 같다. 88은 3콤보, 76s는 4콤보다.
    // 블러프는 너츠의 절반만큼 벳하므로 전체 벳 빈도는 4.5/7이다.
    let betting = solution.root();
    let bet = betting.actions.iter().position(|&a| a == Action::Bet(1.0));
    let frequency = betting.average_frequencies[bet.unwrap()];
    assert_close(Some(frequency), 4.5 / 7.0, 0.01, "벳 빈도");

    // 벳을 받는 AA는 모두 같은 확률로 오므로 평균은 콤보 빈도의 평균이다.
    let facing = solution.node_at("bet100").unwrap();
    for (i, &average) in facing.average_frequencies.iter().enumerate() {
        let sum: f32 = facing.combos.iter().map(|c| c.frequencies[i]).sum();
        let mean = f64::from(sum) / facing.combos.len() as f64;
        assert_close(Some(average), mean, 1e-5, "콜·폴드 평균");
    }
}

#[test]
fn reach_shrinks_with_the_players_own_actions() {
    // OOP가 체크하고 IP의 벳을 받는 지점의 OOP 도달 확률은 체크 빈도만큼이다.
    let solution = solve(&spot("QhQd8s5c2h", "AA", "88,76s", pot_bet())).unwrap();
    let root = solution.root();
    let facing = solution.node_at("check/bet100").unwrap();

    for (before, after) in root.combos.iter().zip(&facing.combos) {
        assert_eq!(before.reach, before.weight);
        assert_eq!(before.combo, after.combo);
        assert_close(
            Some(after.reach),
            f64::from(before.weight * before.frequencies[0]),
            1e-6,
            "도달 확률",
        );
    }
}
