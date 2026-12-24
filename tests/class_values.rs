//! 경계 1(스팟 풀이 공개 인터페이스)의 핸드 클래스 쌍마다의 값 테스트.
//!
//! 정답은 조회한 전략만으로 구한다. 콤보 쌍마다 모든 행동과 카드를 하나씩 따라가며 두 플레이어가
//! 받는 칩과 내는 칩을 센다. 엔진과 달리 수트만 다른 카드를 묶지 않고, 레인지로 합치지도 않는다.

use std::cmp::Ordering;

use gto_solver::{
    BetSize, BetTree, Card, CardSet, ClassValues, Combo, HandClass, Player, Range, Solution,
    SpotConfig, evaluate, parse_cards, solve,
};

const POT: f64 = 100.0;
const OOP: &str = "AA,88,AQs,KJo:0.2,76s:0.5";
const IP: &str = "QQ,99:0.7,AKs,KJo,A5o:0.3";

/// 스트리트마다 벳 크기가 하나인 스팟. 일부러 덜 풀어 두 플레이어가 여러 행동을 섞게 한다.
fn spot(board: &str, effective_stack: f64) -> SpotConfig {
    SpotConfig {
        board: parse_cards(board).unwrap(),
        oop_range: OOP.parse().unwrap(),
        ip_range: IP.parse().unwrap(),
        starting_pot: POT,
        effective_stack,
        bet_tree: BetTree {
            flop: vec![BetSize::Pot(0.75)],
            turn: vec![BetSize::Pot(0.75)],
            river: vec![BetSize::Pot(0.75)],
            raise_cap: 0,
            ..BetTree::default()
        },
        target_exploitability: 0.0,
        max_iterations: 15,
        ..SpotConfig::default()
    }
}

fn cards(combo: Combo) -> CardSet {
    combo.cards().into_iter().collect()
}

fn board_set(spot: &SpotConfig) -> CardSet {
    spot.board.iter().copied().collect()
}

fn class(name: &str) -> HandClass {
    name.parse().unwrap()
}

fn class_pairs() -> impl Iterator<Item = (HandClass, HandClass)> {
    HandClass::all().flat_map(|ip| HandClass::all().map(move |oop| (ip, oop)))
}

/// 콤보 쌍 하나.
struct Pair {
    /// OOP, IP 순.
    combos: [Combo; 2],
    /// 지금까지 받은 칩의 기댓값에서 낸 칩의 기댓값을 뺀 것. OOP, IP 순이다.
    won: [f64; 2],
}

/// 지금까지의 행동과 카드.
#[derive(Clone)]
struct State {
    path: String,
    board: Vec<Card>,
    /// 각자 루트부터 더 낸 칩. OOP, IP 순이다.
    paid: [f64; 2],
    /// 이 스트리트의 직전 행동이 체크였는지.
    checked: bool,
}

struct Enumeration<'a> {
    spot: &'a SpotConfig,
    solution: &'a Solution,
    pairs: Vec<Pair>,
}

impl Enumeration<'_> {
    fn new<'a>(spot: &'a SpotConfig, solution: &'a Solution) -> Enumeration<'a> {
        let board = board_set(spot);
        let playable = |range: &Range| -> Vec<Combo> {
            let combos = range.iter().map(|(combo, _)| combo);
            combos.filter(|combo| !combo.overlaps(board)).collect()
        };
        let (oops, ips) = (playable(&spot.oop_range), playable(&spot.ip_range));
        let mut pairs = Vec::new();
        for &oop in &oops {
            for &ip in ips.iter().filter(|ip| !ip.overlaps(cards(oop))) {
                pairs.push(Pair {
                    combos: [oop, ip],
                    won: [0.0; 2],
                });
            }
        }
        let mut enumeration = Enumeration {
            spot,
            solution,
            pairs,
        };
        let root = State {
            path: String::new(),
            board: spot.board.clone(),
            paid: [0.0; 2],
            checked: false,
        };
        let reach = vec![1.0; enumeration.pairs.len()];
        enumeration.walk(&root, &reach);
        enumeration
    }

    /// 핸드가 끝났다. `share`는 콤보 쌍에서 OOP가 가져가는 팟의 비율이다.
    fn finish(&mut self, state: &State, reach: &[f64], share: impl Fn([Combo; 2]) -> f64) {
        let pot = POT + state.paid[0] + state.paid[1];
        for (pair, reach) in self.pairs.iter_mut().zip(reach) {
            if *reach > 0.0 {
                let oop_share = share(pair.combos);
                pair.won[0] += reach * (oop_share * pot - state.paid[0]);
                pair.won[1] += reach * ((1.0 - oop_share) * pot - state.paid[1]);
            }
        }
    }

    /// 스트리트를 마친 뒤. 리버면 쇼다운하고 아니면 다음 카드를 모두 깐다.
    fn close(&mut self, state: &State, reach: &[f64]) {
        if state.board.len() == 5 {
            return self.finish(state, reach, |combos| {
                let [oop, ip] = combos.map(|combo| {
                    evaluate(state.board.iter().copied().chain(combo.cards()).collect())
                });
                match oop.cmp(&ip) {
                    Ordering::Greater => 1.0,
                    Ordering::Equal => 0.5,
                    Ordering::Less => 0.0,
                }
            });
        }
        let street = if state.board.len() == 3 {
            "turn"
        } else {
            "river"
        };
        let unseen = (52 - state.board.len() - 4) as f64;
        for card in (0..52).filter_map(Card::from_index) {
            if state.board.contains(&card) {
                continue;
            }
            let dealt: Vec<f64> = self
                .pairs
                .iter()
                .zip(reach)
                .map(|(pair, reach)| {
                    let held = pair.combos.iter().any(|&combo| cards(combo).contains(card));
                    if held { 0.0 } else { reach / unseen }
                })
                .collect();
            let mut next = State {
                path: format!("{}/{street}:{card}", state.path),
                checked: false,
                ..state.clone()
            };
            next.board.push(card);
            if state.paid[0] >= self.spot.effective_stack {
                self.close(&next, &dealt);
            } else {
                self.walk(&next, &dealt);
            }
        }
    }

    /// `reach`는 콤보 쌍마다, 그 두 콤보를 들었을 때 여기까지 올 확률이다.
    fn walk(&mut self, state: &State, reach: &[f64]) {
        let node = self.solution.node_at(&state.path).unwrap();
        let actor = usize::from(node.player == Player::Ip);
        for (a, action) in node.actions.iter().enumerate() {
            let mut frequencies = vec![0.0; Combo::COUNT];
            for combo in &node.combos {
                frequencies[combo.combo.index()] = f64::from(combo.frequencies[a]);
            }
            let reach: Vec<f64> = self
                .pairs
                .iter()
                .zip(reach)
                .map(|(pair, reach)| reach * frequencies[pair.combos[actor].index()])
                .collect();
            let action = action.to_string();
            let mut next = state.clone();
            if !next.path.is_empty() {
                next.path.push('/');
            }
            next.path.push_str(&action);
            match action.as_str() {
                "check" if !state.checked => {
                    next.checked = true;
                    self.walk(&next, &reach);
                }
                "check" => self.close(&next, &reach),
                "call" => {
                    next.paid[actor] = next.paid[1 - actor];
                    self.close(&next, &reach);
                }
                "fold" => self.finish(&next, &reach, |_| actor as f64),
                wager => {
                    next.paid[actor] = if wager == "allin" {
                        self.spot.effective_stack
                    } else {
                        next.paid[actor] + 0.75 * (POT + next.paid[0] + next.paid[1])
                    };
                    next.checked = false;
                    self.walk(&next, &reach);
                }
            }
        }
    }

    /// 클래스 쌍의 콤보 쌍 전체의 평균. OOP, IP 순이다. 콤보 쌍이 없으면 `None`.
    fn average(&self, ip: HandClass, oop: HandClass) -> Option<[f64; 2]> {
        let pairs = self.pairs.iter();
        let found: Vec<&Pair> = pairs
            .filter(|pair| pair.combos.map(HandClass::from) == [oop, ip])
            .collect();
        (!found.is_empty()).then(|| {
            [0, 1].map(|player| {
                found.iter().map(|pair| pair.won[player]).sum::<f64>() / found.len() as f64
            })
        })
    }
}

#[track_caller]
fn assert_matches_every_pair(config: &SpotConfig) {
    let solution = solve(config).unwrap();
    let expected = Enumeration::new(config, &solution);
    let [oop_values, ip_values] =
        [Player::Oop, Player::Ip].map(|player| solution.class_values(player));
    let mut checked = 0;
    for (ip, oop) in class_pairs() {
        let found = [oop_values.get(ip, oop).ev, ip_values.get(ip, oop).ev];
        let Some(expected) = expected.average(ip, oop) else {
            assert_eq!(found, [None, None], "IP {ip}, OOP {oop}");
            continue;
        };
        for (found, expected) in found.into_iter().zip(expected) {
            let found = found.unwrap();
            assert!(
                (found - expected).abs() < 1e-3,
                "IP {ip}, OOP {oop}: {found}, 정답 {expected}"
            );
        }
        checked += 1;
    }
    assert!(checked >= 20, "{checked}칸만 확인했다");
}

#[test]
fn a_river_board_matches_a_count_over_every_pair() {
    assert_matches_every_pair(&spot("Ks7d2c9hJd", 300.0));
}

#[test]
fn a_turn_board_matches_a_count_over_every_pair() {
    assert_matches_every_pair(&spot("Ks7d2c9h", 300.0));
}

/// 리버에서 c, d, h를 서로 바꿀 수 있다.
#[test]
fn a_suited_turn_board_matches_a_count_over_every_pair() {
    assert_matches_every_pair(&spot("Ks7s2s9s", 300.0));
}

#[test]
fn a_two_tone_flop_matches_a_count_over_every_pair() {
    assert_matches_every_pair(&spot("Ks7s2c", 300.0));
}

/// 턴에서 콜하면 올인이라 리버는 카드만 깔린다.
#[test]
fn a_monotone_flop_matches_a_count_over_every_pair() {
    assert_matches_every_pair(&spot("Ks7s2s", 200.0));
}

#[test]
fn a_paired_flop_matches_a_count_over_every_pair() {
    assert_matches_every_pair(&spot("KsKd7c", 300.0));
}

/// 두 플레이어의 값은 저마다의 시점에서 따로 더한 것이다.
#[test]
fn the_two_players_share_the_pot() {
    for board in ["Ks7d2c9hJd", "Ks7s2c9h", "Ks7s2s"] {
        let solution = solve(&spot(board, 300.0)).unwrap();
        let [oop_values, ip_values] =
            [Player::Oop, Player::Ip].map(|player| solution.class_values(player));
        let mut checked = 0;
        for (ip, oop) in class_pairs() {
            let (a, b) = (oop_values.get(ip, oop), ip_values.get(ip, oop));
            assert_eq!(a.pairs, b.pairs);
            assert_eq!(a.ev.is_some(), b.ev.is_some());
            if let (Some(a), Some(b)) = (a.ev, b.ev) {
                assert!((a + b - POT).abs() < 1e-9, "{board} {ip} {oop}: {a} + {b}");
                checked += 1;
            }
        }
        assert!(checked >= 20, "{board}: {checked}칸만 확인했다");
    }
}

/// `values`를 상대 클래스의 시작 가중치로 평균한 것과, 기존 조회의 콤보별 EV를 클래스로 평균한 것을
/// 비교한다. `values`의 플레이어가 `path`에서 처음으로 행동해야 한다.
#[track_caller]
fn assert_weighted_average_matches(config: &SpotConfig, solution: &Solution, path: &str) {
    let node = solution.node_at(path).unwrap();
    let values = solution.class_values(node.player);
    let opponent_range = match node.player {
        Player::Oop => &config.ip_range,
        Player::Ip => &config.oop_range,
    };
    let board = board_set(config);
    // 콤보마다, 맞붙을 수 있는 상대 콤보의 가중치 합.
    let against = |combo: Combo| -> f64 {
        opponent_range
            .iter()
            .filter(|(other, _)| !other.overlaps(board) && !other.overlaps(cards(combo)))
            .map(|(_, weight)| f64::from(weight))
            .sum()
    };
    let mut checked = 0;
    for own in HandClass::all() {
        let (mut expected, mut total) = (0.0, 0.0);
        for combo in &node.combos {
            if HandClass::from(combo.combo) == own {
                let against = against(combo.combo);
                expected += against * f64::from(combo.ev.unwrap());
                total += against;
            }
        }
        if total == 0.0 {
            continue;
        }
        let mut found = 0.0;
        for other in HandClass::all() {
            let weight = opponent_range.weight(other.combos().next().unwrap());
            if weight > 0.0 {
                let cell = match node.player {
                    Player::Oop => values.get(other, own),
                    Player::Ip => values.get(own, other),
                };
                if cell.pairs > 0 {
                    found += f64::from(weight) * f64::from(cell.pairs) * cell.ev.unwrap();
                }
            }
        }
        assert!(
            ((found - expected) / total).abs() < 1e-4,
            "{path:?} {own}: {}, 기존 조회 {}",
            found / total,
            expected / total
        );
        checked += 1;
    }
    assert_eq!(checked, 5);
}

#[test]
fn weighting_by_the_range_gives_the_node_evs() {
    for board in ["Ks7d2c9hJd", "Ks7s2c9h", "Ks7s2s", "KsKd7c"] {
        let config = spot(board, 300.0);
        assert_weighted_average_matches(&config, &solve(&config).unwrap(), "");
        // OOP가 벳할 수 없으면 IP의 첫 결정에서의 EV가 루트의 EV와 같다.
        let config = SpotConfig {
            previous_aggressor: Some(Player::Ip),
            ..config
        };
        assert_weighted_average_matches(&config, &solve(&config).unwrap(), "check");
    }
}

#[test]
fn cells_tell_blocked_pairs_from_hands_outside_the_ranges() {
    // OOP의 AKs는 네 콤보 중 하나만 있고, IP의 AKs는 모두 있다.
    let config = SpotConfig {
        oop_range: "QQ,AhKh".parse().unwrap(),
        ip_range: "QQ,AKs".parse().unwrap(),
        ..spot("QsQd7c4h2d", 100.0)
    };
    let values: ClassValues = solve(&config).unwrap().class_values(Player::Ip);
    assert_eq!(values.player(), Player::Ip);
    let get = |ip: &str, oop: &str| {
        let cell = values.get(class(ip), class(oop));
        (cell.pairs, cell.ev.is_some())
    };
    // 남은 Q가 두 장이라 한 사람만 QQ를 들 수 있다.
    assert_eq!(get("QQ", "QQ"), (0, false));
    assert_eq!(get("AKs", "QQ"), (4, true));
    assert_eq!(get("AKs", "AKs"), (12, false));
    assert_eq!(get("QQ", "AKs"), (4, false));
    assert_eq!(get("AKs", "JJ"), (24, false));
}

#[test]
fn thread_count_does_not_change_the_values() {
    for board in ["Ks7s2c9h", "Ks7s2s"] {
        let values = |threads| {
            let config = SpotConfig {
                threads,
                ..spot(board, 300.0)
            };
            solve(&config).unwrap().class_values(Player::Ip)
        };
        assert_eq!(values(1), values(4));
    }
}

/// 루트의 콤보별 EV는 기존 조회와 같고, 최선의 대응을 레인지로 평균하면 exploitability가 된다.
#[test]
fn root_evs_agree_with_the_node_evs_and_the_exploitability() {
    let config = spot("Ks7s2c9h", 300.0);
    let solution = solve(&config).unwrap();
    let node = solution.root();
    let evs = solution.root_evs(Player::Oop);
    assert_eq!(evs.len(), node.combos.len());
    for (found, expected) in evs.iter().zip(&node.combos) {
        assert_eq!(found.combo, expected.combo);
        assert_eq!(found.weight, expected.weight);
        let (found, expected) = (found.ev.unwrap(), f64::from(expected.ev.unwrap()));
        assert!((found - expected).abs() < 1e-4, "{found}, {expected}");
    }

    let mut best = 0.0;
    for player in [Player::Oop, Player::Ip] {
        let (mut sum, mut total) = (0.0, 0.0);
        for ev in solution.root_evs(player) {
            let weight = f64::from(ev.weight) * ev.opponent_reach;
            assert!(ev.best_response_ev.unwrap() >= ev.ev.unwrap() - 1e-9);
            sum += weight * ev.best_response_ev.unwrap();
            total += weight;
        }
        best += sum / total;
    }
    let exploitability = (best - POT) / 2.0 / POT;
    assert!((exploitability - solution.exploitability()).abs() < 1e-9);
}
