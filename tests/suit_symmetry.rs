//! 경계 1(스팟 풀이 공개 인터페이스)의 수트만 다른 카드 묶기 테스트.
//!
//! 엔진은 수트만 다른 턴·리버 카드를 하나만 계산한다. 여기서는 묶지 않고, 조회한 전략으로 모든
//! 카드를 하나씩 깔아 콤보 쌍마다 직접 계산한 값과 비교한다. 잘못 묶었거나 묶인 카드의 콤보를
//! 잘못 바꿔 끼웠으면 exploitability, 도달 확률, EV, 에퀴티가 어긋난다.

use std::cmp::Ordering;
use std::collections::HashMap;

use gto_solver::{
    BetSize, BetTree, Card, CardSet, Combo, NodeStrategy, Player, Solution, SpotConfig, estimate,
    evaluate, parse_cards, solve,
};

const POT: f64 = 100.0;
const OOP: &str = "AA,88,AQs,KJs,76s:0.5";
const IP: &str = "QQ,99:0.7,AKs,T9s,A5o:0.3";

/// 스트리트마다 벳 크기가 하나이고 레이즈가 없는 스팟.
fn spot(board: &str, oop: &str, ip: &str, effective_stack: f64) -> SpotConfig {
    SpotConfig {
        board: parse_cards(board).unwrap(),
        oop_range: oop.parse().unwrap(),
        ip_range: ip.parse().unwrap(),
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
        max_iterations: 20,
        ..SpotConfig::default()
    }
}

/// 지금까지의 행동과 카드.
#[derive(Clone)]
struct State {
    path: String,
    board: Vec<Card>,
    /// 각자 핸드에서 더 낸 칩. OOP, IP 순이다.
    invested: [f64; 2],
    /// 이 스트리트의 직전 행동이 체크였는지.
    checked: bool,
}

impl State {
    fn step(&self, step: &str) -> State {
        let mut next = self.clone();
        if !next.path.is_empty() {
            next.path.push('/');
        }
        next.path.push_str(step);
        next
    }
}

/// 콤보마다의 값. 상대의 도달 확률로만 가중한, 시작 팟을 절반씩 낸 것으로 본 손익이다.
struct Values {
    /// 두 플레이어가 조회한 전략대로 할 때.
    average: Vec<f64>,
    /// `hero`만 콤보마다 가장 좋은 행동을 고를 때.
    best: Vec<f64>,
}

struct Enumeration<'a> {
    spot: &'a SpotConfig,
    solution: &'a Solution,
    /// 보드와 겹치지 않는 콤보와 가중치. OOP, IP 순이다.
    ranges: [Vec<(Combo, f64)>; 2],
    nodes: HashMap<String, NodeStrategy>,
    /// 보드마다 (OOP 콤보, IP 콤보) 쌍의 OOP 승률. 남은 카드를 모두 깔아 센다.
    equities: HashMap<CardSet, Vec<f64>>,
}

fn cards(combo: Combo) -> CardSet {
    combo.cards().into_iter().collect()
}

impl<'a> Enumeration<'a> {
    fn new(spot: &'a SpotConfig, solution: &'a Solution) -> Enumeration<'a> {
        let board: CardSet = spot.board.iter().copied().collect();
        let ranges = [&spot.oop_range, &spot.ip_range].map(|range| {
            range
                .iter()
                .filter(|(combo, _)| !combo.overlaps(board))
                .map(|(combo, weight)| (combo, f64::from(weight)))
                .collect()
        });
        Enumeration {
            spot,
            solution,
            ranges,
            nodes: HashMap::new(),
            equities: HashMap::new(),
        }
    }

    /// (OOP, IP) 콤보 쌍마다의 OOP 승률. 겹치는 쌍의 값은 쓰지 않는다.
    fn equity(&mut self, board: &[Card]) -> Vec<f64> {
        let key: CardSet = board.iter().copied().collect();
        if let Some(found) = self.equities.get(&key) {
            return found.clone();
        }
        let [oop, ip] = &self.ranges;
        let pairs: Vec<(Combo, Combo)> = oop
            .iter()
            .flat_map(|&(a, _)| ip.iter().map(move |&(b, _)| (a, b)))
            .collect();
        let table = if board.len() == 5 {
            let rank =
                |combo: Combo| evaluate(board.iter().copied().chain(combo.cards()).collect());
            pairs
                .iter()
                .map(|&(a, b)| {
                    if a.overlaps(key) || b.overlaps(key) {
                        return 0.0;
                    }
                    match rank(a).cmp(&rank(b)) {
                        Ordering::Greater => 1.0,
                        Ordering::Equal => 0.5,
                        Ordering::Less => 0.0,
                    }
                })
                .collect()
        } else {
            let mut sums = vec![0.0; pairs.len()];
            let share = 1.0 / (52 - board.len() - 4) as f64;
            for card in (0..52).filter_map(Card::from_index) {
                if key.contains(card) {
                    continue;
                }
                let next = self.equity(&[board, &[card]].concat());
                for ((sum, value), &(a, b)) in sums.iter_mut().zip(next).zip(&pairs) {
                    if !cards(a).contains(card) && !cards(b).contains(card) {
                        *sum += value * share;
                    }
                }
            }
            sums
        };
        self.equities.insert(key, table.clone());
        table
    }

    /// `hero`의 콤보 `h`마다, 겹치지 않는 상대 콤보 `v`의 `reach * value(h, v)` 합.
    fn against(
        &self,
        hero: usize,
        villain_reach: &[f64],
        value: impl Fn(usize, usize) -> f64,
    ) -> Vec<f64> {
        self.ranges[hero]
            .iter()
            .enumerate()
            .map(|(h, &(combo, _))| {
                let held = cards(combo);
                self.ranges[1 - hero]
                    .iter()
                    .enumerate()
                    .filter(|(_, (other, _))| !other.overlaps(held))
                    .map(|(v, _)| villain_reach[v] * value(h, v))
                    .sum()
            })
            .collect()
    }

    /// `equity` 표에서 `hero`의 콤보 `h`가 상대 콤보 `v`를 이길 확률.
    fn share(&self, table: &[f64], hero: usize, h: usize, v: usize) -> f64 {
        let width = self.ranges[1].len();
        if hero == 0 {
            table[h * width + v]
        } else {
            1.0 - table[v * width + h]
        }
    }

    /// 스트리트를 마친 뒤. 리버면 쇼다운하고 아니면 다음 카드를 모두 깐다.
    fn close(&mut self, state: &State, hero: usize, own: &[f64], villain: &[f64]) -> Values {
        if state.board.len() == 5 {
            let table = self.equity(&state.board);
            let win = POT / 2.0 + state.invested[1 - hero];
            let lose = POT / 2.0 + state.invested[hero];
            let values = self.against(hero, villain, |h, v| {
                let share = self.share(&table, hero, h, v);
                share * win - (1.0 - share) * lose
            });
            return Values {
                average: values.clone(),
                best: values,
            };
        }
        let street = if state.board.len() == 3 {
            "turn"
        } else {
            "river"
        };
        let all_in = state.invested[0] >= self.spot.effective_stack;
        let share = 1.0 / (52 - state.board.len() - 4) as f64;
        let count = self.ranges[hero].len();
        let mut sum = Values {
            average: vec![0.0; count],
            best: vec![0.0; count],
        };
        for card in (0..52).filter_map(Card::from_index) {
            if state.board.contains(&card) {
                continue;
            }
            let live: Vec<f64> = self.ranges[1 - hero]
                .iter()
                .zip(villain)
                .map(|(&(combo, _), &reach)| {
                    if cards(combo).contains(card) {
                        0.0
                    } else {
                        reach * share
                    }
                })
                .collect();
            let mut next = state.step(&format!("{street}:{card}"));
            next.board.push(card);
            next.checked = false;
            let values = if all_in {
                self.close(&next, hero, own, &live)
            } else {
                self.walk(&next, hero, own, &live)
            };
            for (i, &(combo, _)) in self.ranges[hero].iter().enumerate() {
                if !cards(combo).contains(card) {
                    sum.average[i] += values.average[i];
                    sum.best[i] += values.best[i];
                }
            }
        }
        sum
    }

    /// 결정 노드 아래의 값. `hero`의 노드면 조회한 도달 확률, EV, 에퀴티도 확인한다. `own`은
    /// `hero`가, `villain`은 상대가 여기 올 확률이다.
    fn walk(&mut self, state: &State, hero: usize, own: &[f64], villain: &[f64]) -> Values {
        if !self.nodes.contains_key(&state.path) {
            let node = self.solution.node_at(&state.path).unwrap();
            self.nodes.insert(state.path.clone(), node);
        }
        let node = self.nodes[&state.path].clone();
        let actor = usize::from(node.player == Player::Ip);
        let actions: Vec<String> = node.actions.iter().map(ToString::to_string).collect();
        // 조회 결과에 없는 콤보는 보드와 겹친다.
        let frequencies: Vec<Vec<f64>> = self.ranges[actor]
            .iter()
            .map(|&(combo, _)| {
                node.combos
                    .iter()
                    .find(|c| c.combo == combo)
                    .map_or(vec![0.0; actions.len()], |c| {
                        c.frequencies.iter().map(|&f| f64::from(f)).collect()
                    })
            })
            .collect();
        let count = self.ranges[hero].len();
        let start = if actor == hero {
            f64::NEG_INFINITY
        } else {
            0.0
        };
        let mut sum = Values {
            average: vec![0.0; count],
            best: vec![start; count],
        };
        for (a, action) in actions.iter().enumerate() {
            let choose = |reach: &[f64]| -> Vec<f64> {
                reach
                    .iter()
                    .zip(&frequencies)
                    .map(|(reach, row)| reach * row[a])
                    .collect()
            };
            let (next_own, next_villain) = if actor == hero {
                (choose(own), villain.to_vec())
            } else {
                (own.to_vec(), choose(villain))
            };
            let (own, villain) = (&next_own[..], &next_villain[..]);
            let mut next = state.step(action);
            let pot = POT + next.invested[0] + next.invested[1];
            let values = match action.as_str() {
                "check" if !state.checked => {
                    next.checked = true;
                    self.walk(&next, hero, own, villain)
                }
                "check" => self.close(&next, hero, own, villain),
                "call" => {
                    next.invested[actor] = next.invested[1 - actor];
                    self.close(&next, hero, own, villain)
                }
                "fold" => {
                    let lost = POT / 2.0 + next.invested[actor];
                    let value = if actor == hero { -lost } else { lost };
                    let values = self.against(hero, villain, |_, _| value);
                    Values {
                        average: values.clone(),
                        best: values,
                    }
                }
                wager => {
                    next.invested[actor] = if wager == "allin" {
                        self.spot.effective_stack
                    } else {
                        next.invested[actor] + 0.75 * pot
                    };
                    next.checked = false;
                    self.walk(&next, hero, own, villain)
                }
            };
            for i in 0..count {
                if actor == hero {
                    sum.average[i] += frequencies[i][a] * values.average[i];
                    sum.best[i] = sum.best[i].max(values.best[i]);
                } else {
                    sum.average[i] += values.average[i];
                    sum.best[i] += values.best[i];
                }
            }
        }
        if actor == hero {
            self.check_node(state, hero, &node, own, villain, &sum.average);
        }
        sum
    }

    /// `hero`의 결정 노드에서 조회한 콤보별 결과를 직접 계산한 값과 비교한다.
    fn check_node(
        &mut self,
        state: &State,
        hero: usize,
        node: &NodeStrategy,
        own: &[f64],
        villain: &[f64],
        values: &[f64],
    ) {
        let board: CardSet = state.board.iter().copied().collect();
        let table = self.equity(&state.board);
        let compatible = self.against(hero, villain, |_, _| 1.0);
        let won = self.against(hero, villain, |h, v| self.share(&table, hero, h, v));
        let playable: Vec<(usize, Combo)> = self.ranges[hero]
            .iter()
            .enumerate()
            .filter(|(_, (combo, _))| !combo.overlaps(board))
            .map(|(i, &(combo, _))| (i, combo))
            .collect();
        assert_eq!(node.combos.len(), playable.len(), "{}", state.path);
        for (found, (i, combo)) in node.combos.iter().zip(playable) {
            let what = format!("{}: {combo}", state.path);
            assert_eq!(found.combo, combo, "{what}");
            let reach = f64::from(found.reach);
            assert!(
                (reach - own[i]).abs() < 1e-5,
                "{what} 도달 확률 {reach}, 정답 {}",
                own[i]
            );
            if compatible[i] <= 0.0 {
                assert_eq!((found.ev, found.equity), (None, None), "{what}");
                continue;
            }
            let ev = values[i] / compatible[i] + POT / 2.0 + state.invested[hero];
            let equity = won[i] / compatible[i];
            let actual_ev = f64::from(found.ev.unwrap());
            let actual_equity = f64::from(found.equity.unwrap());
            assert!(
                (actual_ev - ev).abs() < 0.01,
                "{what} EV {actual_ev}, 정답 {ev}"
            );
            assert!(
                (actual_equity - equity).abs() < 1e-4,
                "{what} 에퀴티 {actual_equity}, 정답 {equity}"
            );
        }
    }

    /// 모든 결정 노드를 확인하고 시작 팟 대비 exploitability를 구한다.
    fn exploitability(&mut self) -> f64 {
        let root = State {
            path: String::new(),
            board: self.spot.board.clone(),
            invested: [0.0; 2],
            checked: false,
        };
        let weights = [0, 1]
            .map(|player: usize| -> Vec<f64> { self.ranges[player].iter().map(|c| c.1).collect() });
        let pairs: f64 = self
            .against(0, &weights[1], |_, _| 1.0)
            .iter()
            .zip(&weights[0])
            .map(|(pairs, weight)| pairs * weight)
            .sum();
        let mut total = 0.0;
        for hero in [0, 1] {
            let values = self.walk(&root, hero, &weights[hero], &weights[1 - hero]);
            total += values
                .best
                .iter()
                .zip(&weights[hero])
                .map(|(value, weight)| value * weight)
                .sum::<f64>();
        }
        total / pairs / 2.0 / POT
    }
}

#[track_caller]
fn assert_matches_every_card(config: &SpotConfig) {
    let solution = solve(config).unwrap();
    let expected = Enumeration::new(config, &solution).exploitability();
    assert!(
        (solution.exploitability() - expected).abs() < 1e-6,
        "exploitability {}, 정답 {expected}",
        solution.exploitability()
    );
}

/// 같은 모양이면서 수트 대칭이 없어 아무것도 묶지 않는 트리보다 작은지 확인한다.
#[track_caller]
fn assert_merges_cards(config: &SpotConfig) {
    let rainbow = SpotConfig {
        board: parse_cards(&"Ks7d2c9h"[..config.board.len() * 2]).unwrap(),
        ..config.clone()
    };
    assert!(estimate(config).unwrap().nodes < estimate(&rainbow).unwrap().nodes);
}

#[test]
fn two_tone_flop_matches_a_count_over_every_card() {
    let config = spot("Ks7s2c", OOP, IP, 300.0);
    assert_merges_cards(&config);
    assert_matches_every_card(&config);
}

/// 턴에서 콜하면 올인이라 리버는 카드만 깔린다.
#[test]
fn monotone_flop_matches_a_count_over_every_card() {
    let config = spot("Ks7s2s", OOP, IP, 200.0);
    assert_merges_cards(&config);
    assert_matches_every_card(&config);
}

#[test]
fn paired_flop_matches_a_count_over_every_card() {
    let config = spot("KsKd7c", OOP, IP, 300.0);
    assert_merges_cards(&config);
    assert_matches_every_card(&config);
}

#[test]
fn trips_flop_matches_a_count_over_every_card() {
    let config = spot("KsKhKd", OOP, IP, 300.0);
    assert_merges_cards(&config);
    assert_matches_every_card(&config);
}

#[test]
fn a_turn_board_matches_a_count_over_every_card() {
    let config = spot("Ks7s2s9s", OOP, IP, 300.0);
    assert_merges_cards(&config);
    assert_matches_every_card(&config);
}

/// 하트만 가중치가 달라, 모노톤 플랍에서 c와 d만 서로 바꿀 수 있다.
#[test]
fn a_range_that_favours_one_suit_merges_only_the_others() {
    let oop = "AcKc,AdKd,AhKh:0.5,88,76s";
    let config = spot("Ks7s2s", oop, IP, 300.0);
    assert_merges_cards(&config);
    assert_matches_every_card(&config);

    let nodes = |oop: &str| estimate(&spot("Ks7s2s", oop, IP, 300.0)).unwrap().nodes;
    assert!(nodes("AKs,88,76s") < nodes(oop));
}

#[test]
fn ranges_that_differ_by_suit_are_not_merged() {
    let oop = "AcKc:0.9,AdKd:0.6,AhKh:0.3,88";
    let nodes = |board: &str| estimate(&spot(board, oop, IP, 300.0)).unwrap().nodes;
    assert_eq!(nodes("Ks7s2s"), nodes("Ks7d2c"));
}

/// 묶은 스팟도 스레드 수와 관계없이 비트 단위로 같아야 한다.
#[test]
fn thread_count_does_not_change_a_merged_solve() {
    let solved = |threads: usize| {
        let solution = solve(&SpotConfig {
            threads,
            max_iterations: 10,
            ..spot("Ks7s2s", OOP, IP, 300.0)
        })
        .unwrap();
        let nodes = [
            "",
            "check/check/turn:9h",
            "bet75/call/turn:9d/check/check/river:4h",
        ]
        .map(|path| solution.node_at(path).unwrap());
        (solution.exploitability(), nodes)
    };
    assert_eq!(solved(1), solved(4));
}
