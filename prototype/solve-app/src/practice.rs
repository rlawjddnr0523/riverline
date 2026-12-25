//! 푼 판을 사람이 직접 쳐 보는 연습.
//!
//! 두 사람의 패는 시작 레인지대로 나눠 준다. 상대의 행동은 푼 전략의 비율대로, 바닥에 깔리는 카드는 남은
//! 카드에서 고르게 정한다. 내가 고를 차례가 오거나 판이 끝나면 멈춘다.

use gto_solver::{
    Action, Card, CardSet, Combo, HandCategory, NodeDetails, PathError, Player, SpotConfig,
    SpotError, check_node_path, evaluate,
};

/// 시드에서 이어지는 난수(SplitMix64). 연습용 카드를 섞는 데만 쓴다.
pub struct Dice(u64);

impl Dice {
    pub fn new(seed: u64) -> Dice {
        Dice(seed)
    }

    /// 0 이상 1 미만.
    fn roll(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        mixed ^= mixed >> 31;
        (mixed >> 11) as f64 / (1u64 << 53) as f64
    }

    /// 무게에 비례하는 확률로 고른 번호. 무게가 모두 0이면 `None`이다.
    fn pick(&mut self, weights: &[f64]) -> Option<usize> {
        let mut left = self.roll() * weights.iter().sum::<f64>();
        let picked = weights.iter().position(|&weight| {
            left -= weight;
            left < 0.0
        });
        // 반올림 때문에 끝까지 남았으면 고를 수 있는 마지막 것이다.
        picked.or_else(|| weights.iter().rposition(|&weight| weight > 0.0))
    }
}

/// 멈춘 까닭.
#[derive(Debug)]
pub enum Stop {
    /// 내가 고를 차례다.
    Decision(NodeDetails),
    Over(Ending),
}

/// 판의 끝.
#[derive(Clone, PartialEq, Debug)]
pub struct Ending {
    /// 폴드로 끝났으면 그때까지 깔린 카드, 아니면 다섯 장이다.
    pub board: Vec<Card>,
    /// 비겼으면 `None`이다.
    pub winner: Option<Player>,
    /// 패를 공개했으면 두 사람의 족보. 먼저 하는 쪽부터다.
    pub categories: Option<[HandCategory; 2]>,
    /// 플랍을 시작한 뒤 두 사람이 번 칩. 이기면 처음 팟과 상대가 낸 칩을 얻고, 지면 자기가 낸 칩을
    /// 잃는다. 엔진의 EV와 기준이 같다.
    pub results: [f64; 2],
}

/// 레인지와 보드에 맞게 두 사람의 패를 나눈다. 먼저 하는 쪽부터다. 겹치지 않게 나눌 수 없으면 `None`이다.
pub fn deal(spot: &SpotConfig, dice: &mut Dice) -> Option<[Combo; 2]> {
    let board: CardSet = spot.board.iter().copied().collect();
    let [oop, ip] = [&spot.oop_range, &spot.ip_range].map(|range| {
        range
            .iter()
            .filter(|(combo, _)| !combo.overlaps(board))
            .collect::<Vec<_>>()
    });
    let against = |mine: Combo| -> Vec<f64> {
        let mine: CardSet = mine.cards().into_iter().collect();
        ip.iter()
            .map(|(theirs, weight)| {
                if theirs.overlaps(mine) {
                    0.0
                } else {
                    f64::from(*weight)
                }
            })
            .collect()
    };
    // 상대가 들 수 있는 패의 무게까지 곱해야 두 패가 함께 나올 확률에 비례한다.
    let weights: Vec<f64> = oop
        .iter()
        .map(|&(combo, weight)| f64::from(weight) * against(combo).iter().sum::<f64>())
        .collect();
    let mine = oop[dice.pick(&weights)?].0;
    let theirs = ip[dice.pick(&against(mine))?].0;
    Some([mine, theirs])
}

/// `path`부터 내가 고를 차례나 판의 끝까지 간다. 그동안의 행동과 카드를 `path`에 붙인다.
///
/// `strategy_at`은 결정이 있는 경로의 전략을 알려 준다.
pub fn advance<E: From<SpotError> + From<PathError>>(
    spot: &SpotConfig,
    hands: [Combo; 2],
    hero: Player,
    path: &mut String,
    dice: &mut Dice,
    mut strategy_at: impl FnMut(&str) -> Result<NodeDetails, E>,
) -> Result<Stop, E> {
    loop {
        let step = match check_node_path(spot, path)? {
            Ok(()) => match actions_at(spot, path)?[..] {
                // 고를 것이 하나뿐이면 묻지 않는다.
                [only] => only.to_string(),
                _ => {
                    let details = strategy_at(path)?;
                    let strategy = &details.strategy;
                    if strategy.player == hero {
                        return Ok(Stop::Decision(details));
                    }
                    let hand = hands[index(strategy.player)];
                    let frequencies: Vec<f64> = strategy
                        .combos
                        .iter()
                        .find(|combo| combo.combo == hand)
                        .map(|combo| combo.frequencies.iter().map(|&f| f64::from(f)).collect())
                        .unwrap_or_default();
                    strategy.actions[dice.pick(&frequencies).unwrap_or(0)].to_string()
                }
            },
            Err(PathError::AwaitingCard { street, .. }) => {
                let card = draw(&board_at(spot, path), hands, dice);
                format!("{street}:{card}")
            }
            Err(PathError::HandOver { .. }) => {
                return Ok(Stop::Over(finish(spot, hands, path, dice)));
            }
            Err(error) => return Err(error.into()),
        };
        *path = join(path, &step);
    }
}

fn index(player: Player) -> usize {
    match player {
        Player::Oop => 0,
        Player::Ip => 1,
    }
}

fn join(path: &str, step: &str) -> String {
    if path.is_empty() {
        step.to_string()
    } else {
        format!("{path}/{step}")
    }
}

/// 결정이 있는 `path`에서 고를 수 있는 행동. 전략은 찾지 않고 벳 트리만 본다.
fn actions_at(spot: &SpotConfig, path: &str) -> Result<Vec<Action>, SpotError> {
    // 없는 행동을 물으면 엔진이 할 수 있는 행동을 알려 준다.
    Ok(match check_node_path(spot, &join(path, "?"))? {
        Err(PathError::UnknownAction { available, .. }) => available,
        _ => Vec::new(),
    })
}

fn steps(path: &str) -> impl DoubleEndedIterator<Item = &str> {
    path.split('/').filter(|step| !step.is_empty())
}

/// `path`까지 깔린 카드.
pub fn board_at(spot: &SpotConfig, path: &str) -> Vec<Card> {
    let dealt = steps(path).filter_map(|step| step.split_once(':')?.1.parse().ok());
    spot.board.iter().copied().chain(dealt).collect()
}

/// 아직 아무 데도 나오지 않은 카드 한 장.
fn draw(board: &[Card], hands: [Combo; 2], dice: &mut Dice) -> Card {
    let seen: CardSet = hands
        .iter()
        .flat_map(|hand| hand.cards())
        .chain(board.iter().copied())
        .collect();
    let deck: Vec<Card> = (0..52)
        .filter_map(Card::from_index)
        .filter(|&card| !seen.contains(card))
        .collect();
    deck[(dice.roll() * deck.len() as f64) as usize]
}

/// 끝난 `path`의 승패를 가린다. 도중에 올인하고 콜했으면 남은 카드를 마저 깐다.
fn finish(spot: &SpotConfig, hands: [Combo; 2], path: &str, dice: &mut Dice) -> Ending {
    let mut board = board_at(spot, path);
    let paid = paid(spot, path);
    let (shares, categories) = if steps(path).next_back() == Some("fold") {
        // 거리마다 먼저 하는 쪽부터 번갈아 하므로, 이번 거리의 행동 수가 홀수면 먼저 하는 쪽이 접었다.
        let actions = steps(path).rev().take_while(|step| !step.contains(':'));
        (
            if actions.count() % 2 == 1 {
                [0.0, 1.0]
            } else {
                [1.0, 0.0]
            },
            None,
        )
    } else {
        while board.len() < 5 {
            board.push(draw(&board, hands, dice));
        }
        let ranks = hands.map(|hand| evaluate(board.iter().copied().chain(hand.cards()).collect()));
        let shares = match ranks[0].cmp(&ranks[1]) {
            std::cmp::Ordering::Greater => [1.0, 0.0],
            std::cmp::Ordering::Equal => [0.5, 0.5],
            std::cmp::Ordering::Less => [0.0, 1.0],
        };
        (shares, Some(ranks.map(|rank| rank.category())))
    };
    let pot = spot.starting_pot + paid[0] + paid[1];
    Ending {
        board,
        winner: match shares {
            [1.0, _] => Some(Player::Oop),
            [_, 1.0] => Some(Player::Ip),
            _ => None,
        },
        categories,
        results: [0, 1].map(|player| shares[player] * pot - paid[player]),
    }
}

/// 플랍을 시작한 뒤 `path`까지 두 사람이 낸 칩.
fn paid(spot: &SpotConfig, path: &str) -> [f64; 2] {
    // 앞 거리까지 한 사람이 낸 칩. 거리가 끝나면 두 사람이 낸 칩이 같다.
    let mut before = 0.0;
    let mut bets = [0.0, 0.0];
    let mut player = 0;
    for step in steps(path) {
        if step.contains(':') {
            before += bets[0];
            bets = [0.0, 0.0];
            player = 0;
            continue;
        }
        let number = |prefix: &str| step.strip_prefix(prefix)?.parse::<f64>().ok();
        let theirs = bets[1 - player];
        if let Some(percent) = number("bet") {
            bets[player] = (spot.starting_pot + 2.0 * before) * percent / 100.0;
        } else if let Some(multiple) = number("raise") {
            bets[player] = theirs * multiple;
        } else if step == "allin" {
            bets[player] = spot.effective_stack - before;
        } else if step == "call" {
            bets[player] = theirs;
        }
        player = 1 - player;
    }
    bets.map(|bet| before + bet)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gto_solver::{Solution, parse_cards, solve};
    use std::collections::HashMap;
    use std::error::Error;

    fn spot(board: &str, oop: &str, ip: &str) -> SpotConfig {
        SpotConfig {
            board: parse_cards(board).unwrap(),
            oop_range: oop.parse().unwrap(),
            ip_range: ip.parse().unwrap(),
            starting_pot: 10.0,
            effective_stack: 40.0,
            target_exploitability: 0.005,
            threads: 1,
            ..SpotConfig::default()
        }
    }

    fn combo(text: &str) -> Combo {
        let cards = parse_cards(text).unwrap();
        Combo::new(cards[0], cards[1]).unwrap()
    }

    #[test]
    fn hands_come_out_as_often_as_the_ranges_say() {
        // 보드에 A가 한 장 있어 AA는 세 가지이고, 두 사람이 함께 AA를 들 수는 없다.
        // AA와 QQ 18, KK(절반)와 AA 9, KK와 QQ 18의 비율로 나온다.
        let spot = spot("As7d2c5h9s", "AA,KK:0.5", "AA,QQ");
        let mut dice = Dice::new(1);
        const DEALS: usize = 20_000;
        let mut aces = [0, 0];
        for _ in 0..DEALS {
            let hands = deal(&spot, &mut dice).unwrap();
            for (count, hand) in aces.iter_mut().zip(hands) {
                *count += usize::from(hand.cards()[0].rank() == 12);
            }
            assert!(!hands[0].overlaps(hands[1].cards().into_iter().collect()));
        }
        let share = aces.map(|count| count as f64 / DEALS as f64);
        assert!((share[0] - 0.4).abs() < 0.015, "{share:?}");
        assert!((share[1] - 0.2).abs() < 0.015, "{share:?}");
        let impossible = SpotConfig {
            oop_range: "AA".parse().unwrap(),
            ip_range: "AA".parse().unwrap(),
            ..spot
        };
        assert_eq!(deal(&impossible, &mut dice), None);
    }

    #[test]
    fn the_chips_go_to_the_winner() {
        let spot = spot("Ks7d2c", "22+", "22+");
        let hands = [combo("KdKh"), combo("QdQh")];
        let end = |hands: [Combo; 2], path: &str| finish(&spot, hands, path, &mut Dice::new(1));

        // 팟 10에서 7.5를 걸었고 먼저 하는 쪽이 접었다.
        let fold = end(hands, "check/bet75/fold");
        assert_eq!(fold.winner, Some(Player::Ip));
        assert_eq!(fold.results, [0.0, 10.0]);
        assert_eq!((fold.board.len(), fold.categories), (3, None));
        // 턴에서 팟 25의 절반을 걸었다가 세 배로 올린 상대에게 접었다.
        let raised = end(hands, "check/bet75/call/turn:3h/bet50/raise3/fold");
        assert_eq!(raised.results, [-20.0, 30.0]);
        assert_eq!(raised.winner, Some(Player::Ip));
        // 끝까지 갔다.
        let river = "check/check/turn:3h/check/check/river:4h/bet50/call";
        let shown = end(hands, river);
        assert_eq!(shown.results, [15.0, -5.0]);
        assert_eq!(
            shown.categories,
            Some([HandCategory::Trips, HandCategory::OnePair])
        );
        let split = end([combo("AdQh"), combo("AhQd")], river);
        assert_eq!((split.winner, split.results), (None, [5.0, 5.0]));
        // 플랍에서 올인하고 콜했으면 남은 카드를 깐다.
        let all_in = end(hands, "check/bet75/allin/call");
        assert_eq!(all_in.board.len(), 5);
        assert!([[50.0, -40.0], [-40.0, 50.0]].contains(&all_in.results));
    }

    /// 내 쪽도 전략대로 고르면 번 칩의 평균이 엔진이 구한 EV와 같아야 한다. 카드 나누기, 상대의 행동,
    /// 승패, 칩 계산을 한꺼번에 확인한다.
    #[test]
    fn playing_the_strategy_earns_what_the_solution_says() {
        let spot = spot("Ks7d2c5h", "88+,A9s+,KTs+,AQo+", "66+,ATs+,KJs+,AJo+");
        let solution: Solution = solve(&spot).unwrap();
        let (mut earned, mut total) = (0.0, 0.0);
        for root in solution.root_evs(Player::Oop) {
            if let Some(ev) = root.ev {
                let weight = f64::from(root.weight) * root.opponent_reach;
                earned += weight * ev;
                total += weight;
            }
        }
        let expected = earned / total;

        const HANDS: u32 = 20_000;
        let mut known: HashMap<String, NodeDetails> = HashMap::new();
        let mut dice = Dice::new(7);
        let mut results = Vec::new();
        for number in 0..HANDS {
            let hero = if number % 2 == 0 {
                Player::Oop
            } else {
                Player::Ip
            };
            let hands = deal(&spot, &mut dice).unwrap();
            let mut path = String::new();
            let ending = loop {
                let stop = advance(&spot, hands, hero, &mut path, &mut dice, |path| {
                    if !known.contains_key(path) {
                        known.insert(path.to_string(), solution.details_at(path)?);
                    }
                    Ok::<_, Box<dyn Error>>(known[path].clone())
                });
                match stop.unwrap() {
                    Stop::Over(ending) => break ending,
                    Stop::Decision(details) => {
                        let strategy = details.strategy;
                        assert_eq!(strategy.player, hero);
                        let mine = hands[index(hero)];
                        let mine = strategy.combos.iter().find(|c| c.combo == mine).unwrap();
                        let frequencies: Vec<f64> =
                            mine.frequencies.iter().map(|&f| f64::from(f)).collect();
                        let action = strategy.actions[dice.pick(&frequencies).unwrap()];
                        path = join(&path, &action.to_string());
                    }
                }
            };
            // 두 사람이 번 칩의 합은 언제나 처음 팟이다.
            assert!((ending.results.iter().sum::<f64>() - 10.0).abs() < 1e-9);
            results.push(ending.results[0]);
        }
        let count = f64::from(HANDS);
        let mean = results.iter().sum::<f64>() / count;
        let variance = results.iter().map(|r| (r - mean).powi(2)).sum::<f64>() / count;
        let error = (variance / count).sqrt();
        assert!(
            (mean - expected).abs() < 4.0 * error,
            "{mean} {expected} {error}"
        );
        assert!(error < 0.1, "{error}");
    }
}
