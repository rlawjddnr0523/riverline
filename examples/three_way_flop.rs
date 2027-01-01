//! 시험용: 셋이 보는 플랍을 작게 줄여 직접 풀어, 자리마다 승률에 비해 팟을 얼마나 얻는지 잰다.
//!
//! 줄인 것은 두 가지다. 앞으로 깔릴 카드는 무작위로 고른 몇 장만 깔리고, 두 상대끼리의 카드 겹침은 무시한다
//! (프리플랍의 `RivalOverlap::Ignored`와 같다). 벳 트리는 `BetTree::reduced`의 규칙을 셋으로 넓힌 것이다.
//! 두 명으로도 풀 수 있어, 엔진의 답과 견줘 이 프로그램이 맞는지 확인한다.
//!
//! - `check`: 턴부터 두 명으로 풀어 엔진과 견준다. 줄인 것이 없어 같아야 한다.
//! - `sample <턴 수> <리버 수>`: 플랍부터 두 명으로, 카드를 줄여 풀어 엔진과 견준다.
//! - `solve <상황 파일> <플랍 수> <턴 수> <리버 수> <반복> <스레드 수>`: 셋이 보는 상황들을 푼다.

use std::error::Error;
use std::time::Instant;

use gto_solver::{
    BetTree, Card, CardSet, Combo, FlopList, HandClass, HandRank, Player, Range, RootEv,
    SpotConfig, evaluate, parse_cards, representative_flops, solve,
};
use rayon::prelude::*;
use serde_json::{Value, json};

const FLOP_BET: f64 = 0.5;
const LATER_BET: f64 = 0.75;
const RAISE: f64 = 3.0;
const ALL_IN_THRESHOLD: f64 = 0.12;

/// 결정하는 곳 하나, 끝나는 곳 하나, 또는 카드가 깔리는 곳 하나.
enum Node {
    Decide {
        player: usize,
        /// 이 스트리트에서, 앞에 있는 결정들의 행동 수의 합.
        row: usize,
        /// 첫 행동이 폴드면 그때까지 낸 칩.
        fold_paid: Option<f64>,
        next: Vec<Node>,
    },
    Deal(Box<Node>),
    /// `active`에 하나만 남았으면 그가 가져가고, 아니면 쇼다운이다. `paid`는 플랍부터 낸 칩이다.
    End {
        active: Vec<bool>,
        paid: Vec<f64>,
        pot: f64,
    },
}

/// 트리를 만드는 동안의 상태. 칩은 bb다.
#[derive(Clone)]
struct Hand {
    street: usize,
    /// 앞 스트리트까지의 팟과 남은 스택.
    pot: f64,
    stack: f64,
    active: Vec<bool>,
    /// 앞 스트리트까지 낸 칩과 이 스트리트에서 낸 칩.
    paid: Vec<f64>,
    put: Vec<f64>,
    waiting: Vec<usize>,
    raises: u32,
    /// 앞 스트리트와 이 스트리트에서 마지막으로 올린 자리.
    before: Option<usize>,
    raiser: Option<usize>,
}

/// 스트리트마다, 결정들의 행동 수의 합.
type Rows = [usize; 3];

impl Hand {
    fn start(players: usize, street: usize, pot: f64, stack: f64, before: Option<usize>) -> Hand {
        Hand {
            street,
            pot,
            stack,
            active: vec![true; players],
            paid: vec![0.0; players],
            put: vec![0.0; players],
            waiting: (0..players).collect(),
            raises: 0,
            before,
            raiser: None,
        }
    }

    fn end(&self) -> Node {
        let paid = self.paid.iter().zip(&self.put).map(|(a, b)| a + b);
        Node::End {
            active: self.active.clone(),
            paid: paid.collect(),
            pot: self.pot + self.put.iter().sum::<f64>(),
        }
    }

    fn grow(mut self, rows: &mut Rows) -> Node {
        let left = self.active.iter().filter(|&&active| active).count();
        if left == 1 {
            return self.end();
        }
        let Some(&player) = self.waiting.first() else {
            if self.street == 2 {
                return self.end();
            }
            let highest = self.put.iter().copied().fold(0.0, f64::max);
            for (paid, put) in self.paid.iter_mut().zip(&mut self.put) {
                *paid += *put;
                self.pot += *put;
                *put = 0.0;
            }
            self.stack -= highest;
            self.street += 1;
            self.before = self.raiser.take();
            self.raises = 0;
            self.waiting = if self.stack > 1e-9 {
                (0..self.active.len())
                    .filter(|&at| self.active[at])
                    .collect()
            } else {
                Vec::new()
            };
            return Node::Deal(Box::new(self.grow(rows)));
        };
        let highest = self.put.iter().copied().fold(0.0, f64::max);
        let mut options: Vec<Hand> = Vec::new();
        let mut fold_paid = None;
        let answered = |hand: &Hand| {
            let mut hand = hand.clone();
            hand.waiting.remove(0);
            hand
        };
        if highest > 0.0 {
            let mut fold = answered(&self);
            fold.active[player] = false;
            fold_paid = Some(self.paid[player] + self.put[player]);
            options.push(fold);
            let mut call = answered(&self);
            call.put[player] = highest;
            options.push(call);
        } else {
            options.push(answered(&self));
        }
        let mut amounts = Vec::new();
        if highest == 0.0 {
            // 앞 스트리트에서 마지막으로 올린 사람이 뒤에 남아 있으면 먼저 벳하지 않는다.
            let donk = self
                .before
                .is_some_and(|at| at != player && self.waiting.contains(&at));
            if !donk {
                let size = if self.street == 0 {
                    FLOP_BET
                } else {
                    LATER_BET
                };
                amounts.push(size * self.pot);
                if self.street == 2 {
                    amounts.push(self.stack);
                }
            }
        } else if self.raises < 1 && highest < self.stack {
            amounts.push(RAISE * highest);
        }
        let others: f64 = self.put.iter().sum::<f64>() - self.put[player];
        let mut used: Vec<f64> = Vec::new();
        for amount in amounts {
            let limit = ALL_IN_THRESHOLD * (self.pot + others + amount) + 1e-9;
            let amount = if self.stack - amount > limit {
                amount
            } else {
                self.stack
            };
            if used.contains(&amount) {
                continue;
            }
            used.push(amount);
            let mut hand = answered(&self);
            hand.put[player] = amount;
            hand.raises += u32::from(highest > 0.0);
            hand.raiser = Some(player);
            let count = self.active.len();
            hand.waiting = (1..count)
                .map(|step| (player + step) % count)
                .filter(|&at| self.active[at])
                .collect();
            options.push(hand);
        }
        let row = rows[self.street];
        rows[self.street] += options.len();
        Node::Decide {
            player,
            row,
            next: options.into_iter().map(|hand| hand.grow(rows)).collect(),
            fold_paid,
        }
    }
}

/// 카드가 깔린 보드 하나.
struct Board {
    /// 콤보마다, 이 카드가 깔릴 때 곱하는 수. 카드와 겹치면 0이다. 처음 보드는 비어 있다.
    dealt: Vec<f64>,
    /// 셋이 함께 겪는 확률을 맞추는 수.
    scale: f64,
    next: Vec<usize>,
    /// 리버면, 약한 순으로 늘어놓은 콤보와 핸드 랭크가 같은 묶음의 끝.
    order: Vec<u16>,
    ties: Vec<usize>,
    /// 같은 스트리트의 보드 중 몇 번째인지.
    index: usize,
}

/// 카드가 깔린 보드와 자리마다의 레인지를 받아, 콤보마다의 가치를 낸다.
type AfterDeal<'a> = &'a mut dyn FnMut(usize, &[&[f64]]) -> Vec<f64>;

struct Game {
    players: usize,
    combos: Vec<Combo>,
    cards: Vec<[usize; 2]>,
    root: Node,
    rows: Rows,
    boards: Vec<Board>,
    /// 스트리트마다의 보드 수.
    counts: Rows,
    first: usize,
    /// 자리마다, 콤보마다의 가중치.
    ranges: Vec<Vec<f64>>,
}

struct Tables {
    regrets: [Vec<f32>; 3],
    sums: [Vec<f32>; 3],
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// 누적값을 고치며 지금 전략의 가치를 낸다.
    Learn(u32),
    /// 평균 전략의 가치.
    Average,
    /// 자기만 가장 좋은 행동을 하고 상대는 평균 전략을 쓸 때의 가치.
    Best,
    /// 아무도 벳하지 않고 끝까지 갈 때의 가치. 승률에 팟을 곱한 것이다.
    CheckDown,
}

/// 같은 결과를 내는 작은 난수.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut x = self.0;
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((x ^ (x >> 31)) % limit as u64) as usize
    }
}

struct Setup<'a> {
    board: &'a [Card],
    pot: f64,
    stack: f64,
    before: Option<usize>,
    /// 플랍에서 행동하는 순서.
    ranges: Vec<Vec<f64>>,
    /// 턴과 리버에 깔릴 카드의 수. 0이면 모두 깐다.
    turns: usize,
    rivers: usize,
    seed: u64,
}

impl Game {
    /// `ranges`는 콤보 번호마다의 가중치다.
    fn new(setup: &Setup) -> Game {
        let players = setup.ranges.len();
        let start: CardSet = setup.board.iter().copied().collect();
        let combos: Vec<Combo> = (0..1326)
            .filter_map(Combo::from_index)
            .filter(|combo| !combo.overlaps(start))
            .filter(|combo| setup.ranges.iter().any(|range| range[combo.index()] > 1e-4))
            .collect();
        let first = setup.board.len() - 3;
        let mut rows = [0; 3];
        let hand = Hand::start(players, first, setup.pot, setup.stack, setup.before);
        let root = hand.grow(&mut rows);
        let mut game = Game {
            players,
            cards: combos
                .iter()
                .map(|combo| combo.cards().map(|card| card.index()))
                .collect(),
            ranges: setup
                .ranges
                .iter()
                .map(|range| {
                    let most = range.iter().copied().fold(0.0, f64::max);
                    combos
                        .iter()
                        .map(|combo| range[combo.index()] / most)
                        .collect()
                })
                .collect(),
            combos,
            root,
            rows,
            boards: Vec::new(),
            counts: [0; 3],
            first,
        };
        let mut random = Random(setup.seed);
        game.add(
            setup.board.to_vec(),
            [setup.turns, setup.rivers],
            &mut random,
        );
        game
    }

    fn add(&mut self, cards: Vec<Card>, counts: [usize; 2], random: &mut Random) -> usize {
        let street = cards.len() - 3;
        let held: CardSet = cards.iter().copied().collect();
        let at = self.boards.len();
        self.boards.push(Board {
            dealt: Vec::new(),
            scale: 1.0,
            next: Vec::new(),
            order: Vec::new(),
            ties: Vec::new(),
            index: self.counts[street],
        });
        self.counts[street] += 1;
        if street == 2 {
            let mut ranked: Vec<(HandRank, u16)> = self
                .combos
                .iter()
                .enumerate()
                .filter(|(_, combo)| !combo.overlaps(held))
                .map(|(slot, combo)| {
                    let mut all = held;
                    combo.cards().into_iter().for_each(|card| all.insert(card));
                    (evaluate(all), slot as u16)
                })
                .collect();
            ranked.sort_unstable();
            let ends = (1..=ranked.len())
                .filter(|&end| end == ranked.len() || ranked[end].0 != ranked[end - 1].0);
            self.boards[at].ties = ends.collect();
            self.boards[at].order = ranked.into_iter().map(|(_, slot)| slot).collect();
            return at;
        }
        let mut deck: Vec<Card> = (0..52)
            .filter_map(Card::from_index)
            .filter(|&card| !held.contains(card))
            .collect();
        let all = deck.len();
        let count = match counts[street] {
            0 => all,
            count => count.min(all),
        };
        for index in 0..count {
            let other = index + random.below(all - index);
            deck.swap(index, other);
        }
        deck.truncate(count);
        // 손에 든 카드가 뽑힌 카드에 있으면 그만큼 덜 깔리므로, 나머지가 깔릴 확률을 키운다.
        let held: Vec<f64> = self
            .combos
            .iter()
            .map(|combo| {
                let blocked = deck
                    .iter()
                    .filter(|card| combo.cards().contains(card))
                    .count();
                count as f64 / (count - blocked) as f64
            })
            .collect();
        let (all, players) = (all as f64, self.players as f64);
        let scale = (all / (all - 2.0 * players)) * ((all - 2.0) / all).powf(players);
        for card in deck {
            let mut cards = cards.clone();
            cards.push(card);
            let next = self.add(cards, counts, random);
            let board = &mut self.boards[next];
            board.scale = scale / count as f64;
            let dealt = self.combos.iter().zip(&held).map(|(combo, &held)| {
                if combo.cards().contains(&card) {
                    0.0
                } else {
                    held
                }
            });
            board.dealt = dealt.collect();
            self.boards[at].next.push(next);
        }
        at
    }

    fn tables(&self) -> Tables {
        let empty = |street: usize| {
            vec![0.0f32; self.rows[street] * self.counts[street] * self.combos.len()]
        };
        Tables {
            regrets: std::array::from_fn(empty),
            sums: std::array::from_fn(empty),
        }
    }

    /// `hero`의 콤보마다의 가치. 상대들이 여기까지 올 확률로만 가중한다.
    fn value(&self, tables: &mut Tables, hero: usize, mode: Mode) -> Vec<f64> {
        let reaches: Vec<&[f64]> = self.ranges.iter().map(Vec::as_slice).collect();
        if mode == Mode::CheckDown {
            let end = Node::End {
                active: vec![true; self.players],
                paid: vec![0.0; self.players],
                pot: 1.0,
            };
            return self.run_out(&end, 0, self.first, hero, &reaches, tables, mode);
        }
        self.walk(&self.root, 0, self.first, hero, &reaches, tables, mode)
    }

    /// 남은 카드를 모두 깔고 `end`의 가치를 낸다.
    #[allow(clippy::too_many_arguments)]
    fn run_out(
        &self,
        end: &Node,
        board: usize,
        street: usize,
        hero: usize,
        reaches: &[&[f64]],
        tables: &mut Tables,
        mode: Mode,
    ) -> Vec<f64> {
        if street == 2 {
            return self.walk(end, board, street, hero, reaches, tables, mode);
        }
        self.deal(board, reaches, &mut |next, reaches| {
            self.run_out(end, next, street + 1, hero, reaches, tables, mode)
        })
    }

    fn deal(&self, board: usize, reaches: &[&[f64]], after: AfterDeal) -> Vec<f64> {
        let mut out = vec![0.0; self.combos.len()];
        for &next in &self.boards[board].next {
            let Board { dealt, scale, .. } = &self.boards[next];
            let reaches: Vec<Vec<f64>> = reaches
                .iter()
                .map(|reach| reach.iter().zip(dealt).map(|(a, b)| a * b).collect())
                .collect();
            let reaches: Vec<&[f64]> = reaches.iter().map(Vec::as_slice).collect();
            let values = after(next, &reaches);
            for ((out, value), dealt) in out.iter_mut().zip(values).zip(dealt) {
                *out += value * dealt * scale;
            }
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn walk(
        &self,
        node: &Node,
        board: usize,
        street: usize,
        hero: usize,
        reaches: &[&[f64]],
        tables: &mut Tables,
        mode: Mode,
    ) -> Vec<f64> {
        let width = self.combos.len();
        match node {
            Node::Deal(after) => self.deal(board, reaches, &mut |next, reaches| {
                self.walk(after, next, street + 1, hero, reaches, tables, mode)
            }),
            Node::End { active, paid, pot } => {
                self.settle(&self.boards[board], hero, reaches, active, paid[hero], *pot)
            }
            Node::Decide {
                player,
                row,
                fold_paid,
                next,
            } => {
                let count = next.len();
                let start = (self.boards[board].index * self.rows[street] + row) * width;
                let cells = start..start + count * width;
                let from = match mode {
                    Mode::Learn(_) => &tables.regrets[street][cells.clone()],
                    _ => &tables.sums[street][cells.clone()],
                };
                let strategy = matched(from, count, width);
                let own = reaches[*player];
                let reaches = reaches.to_vec();
                let mut values = Vec::with_capacity(count);
                for (index, next) in next.iter().enumerate() {
                    if let (0, Some(paid), true) = (index, fold_paid, *player == hero) {
                        // 자기가 폴드한 뒤에는 무슨 일이 있어도 낸 칩을 잃을 뿐이다.
                        let mut lost = self.come(hero, &reaches);
                        lost.iter_mut().for_each(|lost| *lost *= -paid);
                        values.push(lost);
                        continue;
                    }
                    let strategy = &strategy[index * width..][..width];
                    let reach: Vec<f64> = own.iter().zip(strategy).map(|(a, b)| a * b).collect();
                    let mut reaches = reaches.clone();
                    reaches[*player] = &reach;
                    values.push(self.walk(next, board, street, hero, &reaches, tables, mode));
                }
                let mut out = vec![0.0; width];
                if *player != hero {
                    for values in &values {
                        out.iter_mut()
                            .zip(values)
                            .for_each(|(out, value)| *out += value);
                    }
                    return out;
                }
                if mode == Mode::Best {
                    out.copy_from_slice(&values[0]);
                    for values in &values[1..] {
                        out.iter_mut()
                            .zip(values)
                            .for_each(|(out, value)| *out = out.max(*value));
                    }
                    return out;
                }
                for (values, strategy) in values.iter().zip(strategy.chunks_exact(width)) {
                    for ((out, value), chance) in out.iter_mut().zip(values).zip(strategy) {
                        *out += value * chance;
                    }
                }
                let Mode::Learn(iteration) = mode else {
                    return out;
                };
                let past = f64::from(iteration - 1);
                let gain = (past.powf(1.5) / (past.powf(1.5) + 1.0)) as f32;
                let fade = (past / (past + 1.0)).powi(2) as f32;
                let regrets = tables.regrets[street][cells.clone()].chunks_exact_mut(width);
                let sums = tables.sums[street][cells].chunks_exact_mut(width);
                let rows = values.iter().zip(strategy.chunks_exact(width));
                for ((regrets, sums), (values, strategy)) in regrets.zip(sums).zip(rows) {
                    for at in 0..width {
                        let old = regrets[at];
                        let kept = if old > 0.0 { old * gain } else { old * 0.5 };
                        regrets[at] = kept + (values[at] - out[at]) as f32;
                        sums[at] = sums[at] * fade + (own[at] * strategy[at]) as f32;
                    }
                }
                out
            }
        }
    }

    /// 콤보마다, 상대들이 모두 겹치지 않는 패로 여기까지 올 확률.
    fn come(&self, hero: usize, reaches: &[&[f64]]) -> Vec<f64> {
        let mut come = vec![1.0; self.combos.len()];
        for rival in (0..self.players).filter(|&at| at != hero) {
            let seen = self.compatible(reaches[rival]);
            come.iter_mut()
                .zip(seen)
                .for_each(|(come, seen)| *come *= seen);
        }
        come
    }

    /// 끝난 뒤 `hero`가 콤보마다 얻는 양.
    fn settle(
        &self,
        board: &Board,
        hero: usize,
        reaches: &[&[f64]],
        active: &[bool],
        paid: f64,
        pot: f64,
    ) -> Vec<f64> {
        let width = self.combos.len();
        let rivals = (0..self.players).filter(|&at| at != hero);
        let alone = active.iter().filter(|&&active| active).count() == 1;
        // 여기까지 온 확률과, 지지 않을 때 팟에서 얻는 몫을 상대마다 곱해 나간다. 몫은 비기는 사람 수마다다.
        let mut come = vec![1.0; width];
        let mut shares = vec![[1.0, 0.0, 0.0]; width];
        for rival in rivals {
            let reach = &reaches[rival];
            let seen = self.compatible(reach);
            for (come, seen) in come.iter_mut().zip(&seen) {
                *come *= seen;
            }
            if !active[hero] || alone {
                continue;
            }
            if !active[rival] {
                for (shares, seen) in shares.iter_mut().zip(&seen) {
                    shares.iter_mut().for_each(|share| *share *= seen);
                }
                continue;
            }
            let faced = self.showdown(board, reach);
            for (shares, [win, tie]) in shares.iter_mut().zip(faced) {
                let [none, one, _] = *shares;
                *shares = [
                    none * win,
                    one * win + none * tie,
                    shares[2] * win + one * tie,
                ];
            }
        }
        (0..width)
            .map(|at| {
                let won = if !active[hero] {
                    0.0
                } else if alone {
                    come[at]
                } else {
                    let [none, one, two] = shares[at];
                    none + one / 2.0 + two / 3.0
                };
                pot * won - paid * come[at]
            })
            .collect()
    }

    /// 콤보마다, 그것과 겹치지 않는 상대 콤보의 합.
    fn compatible(&self, reach: &[f64]) -> Vec<f64> {
        let mut cards = [0.0; 52];
        let mut total = 0.0;
        for (reach, held) in reach.iter().zip(&self.cards) {
            total += reach;
            held.iter().for_each(|&card| cards[card] += reach);
        }
        let seen = reach
            .iter()
            .zip(&self.cards)
            .map(|(reach, held)| total - cards[held[0]] - cards[held[1]] + reach);
        seen.collect()
    }

    /// 콤보마다, 이기는 상대 콤보의 합과 비기는 상대 콤보의 합.
    fn showdown(&self, board: &Board, reach: &[f64]) -> Vec<[f64; 2]> {
        let mut out = vec![[0.0; 2]; reach.len()];
        let mut cards = [0.0; 52];
        let mut total = 0.0;
        let mut start = 0;
        for &end in &board.ties {
            let group = &board.order[start..end];
            for &slot in group {
                let slot = usize::from(slot);
                let [a, b] = self.cards[slot];
                out[slot][0] = total - cards[a] - cards[b];
            }
            for &slot in group {
                let slot = usize::from(slot);
                total += reach[slot];
                self.cards[slot]
                    .iter()
                    .for_each(|&card| cards[card] += reach[slot]);
            }
            for &slot in group {
                let slot = usize::from(slot);
                let [a, b] = self.cards[slot];
                // 같은 콤보는 두 카드에서 한 번씩, 두 번 빠졌으므로 한 번 더한다.
                out[slot][1] = total - cards[a] - cards[b] + reach[slot] - out[slot][0];
            }
            start = end;
        }
        out
    }

    /// 자리마다 `(콤보마다 가중치, 콤보마다 가치)`를 더한 결과.
    fn report(&self, tables: &mut Tables) -> Outcome {
        let mut outcome = Outcome::default();
        for hero in 0..self.players {
            let mut weights = self.ranges[hero].clone();
            for rival in (0..self.players).filter(|&at| at != hero) {
                let seen = self.compatible(&self.ranges[rival]);
                weights
                    .iter_mut()
                    .zip(seen)
                    .for_each(|(weight, seen)| *weight *= seen);
            }
            let total: f64 = weights.iter().sum();
            let mut mean = |mode| {
                let values = self.value(tables, hero, mode);
                let own = values.iter().zip(&self.ranges[hero]);
                let mut classes = vec![0.0; HandClass::COUNT];
                for ((value, weight), combo) in own.zip(&self.combos) {
                    classes[HandClass::from(*combo).index()] += value * weight / total;
                }
                classes
            };
            outcome.equity.push(mean(Mode::CheckDown));
            outcome.value.push(mean(Mode::Average));
            outcome.best.push(mean(Mode::Best).iter().sum());
            let mut classes = vec![0.0; HandClass::COUNT];
            for (weight, combo) in weights.iter().zip(&self.combos) {
                classes[HandClass::from(*combo).index()] += weight / total;
            }
            outcome.weight.push(classes);
        }
        outcome
    }

    fn run(&self, iterations: u32) -> (Tables, Outcome) {
        let mut tables = self.tables();
        for iteration in 1..=iterations {
            for hero in 0..self.players {
                self.value(&mut tables, hero, Mode::Learn(iteration));
            }
        }
        let outcome = self.report(&mut tables);
        (tables, outcome)
    }

    fn bytes(&self) -> usize {
        let cells: usize = (0..3).map(|at| self.rows[at] * self.counts[at]).sum();
        8 * cells * self.combos.len()
    }
}

/// 자리마다, 클래스마다. 가중치의 합은 1이고 나머지는 가중치를 곱한 값이다.
#[derive(Default)]
struct Outcome {
    weight: Vec<Vec<f64>>,
    /// 끝까지 체크만 할 때 얻는 팟의 몫(0~1).
    equity: Vec<Vec<f64>>,
    /// 평균 전략으로 얻는 bb.
    value: Vec<Vec<f64>>,
    /// 자기만 가장 좋은 행동을 할 때 얻는 bb.
    best: Vec<f64>,
}

impl Outcome {
    fn print(&self, pot: f64) {
        for player in 0..self.value.len() {
            let sum = |values: &[f64]| values.iter().sum::<f64>();
            let value = sum(&self.value[player]);
            println!(
                "    {}번째: 승률 {:.2}%, 얻은 팟 {:.2}%, 혼자 바꿔 더 버는 양 {:.3}% (팟 대비)",
                player + 1,
                100.0 * sum(&self.equity[player]),
                100.0 * value / pot,
                100.0 * (self.best[player] - value) / pot
            );
        }
    }
}

/// 음수를 빼고 비율로 바꾼다. 모두 0이면 고르게 나눈다.
fn matched(values: &[f32], count: usize, width: usize) -> Vec<f64> {
    let mut out = vec![0.0; count * width];
    let mut totals = vec![0.0; width];
    for (out, values) in out.chunks_exact_mut(width).zip(values.chunks_exact(width)) {
        for ((out, value), total) in out.iter_mut().zip(values).zip(&mut totals) {
            *out = f64::from(value.max(0.0));
            *total += *out;
        }
    }
    for out in out.chunks_exact_mut(width) {
        for (out, total) in out.iter_mut().zip(&totals) {
            *out = if *total > 0.0 {
                *out / total
            } else {
                1.0 / count as f64
            };
        }
    }
    out
}

fn by_combo(classes: &[f64]) -> Vec<f64> {
    let mut range = vec![0.0; 1326];
    for class in HandClass::all() {
        for combo in class.combos() {
            range[combo.index()] = classes[class.index()];
        }
    }
    range
}

/// 엔진과 견줄 두 레인지. 먼저 행동하는 쪽은 넓고 뒤쪽은 좁다.
fn two_ranges() -> [Vec<f64>; 2] {
    let strength = |class: HandClass| {
        let rivals = HandClass::all();
        let equity = rivals.map(|rival| gto_solver::all_in_matchup(class, rival).equity());
        equity.sum::<f64>()
    };
    let mut order: Vec<HandClass> = HandClass::all().collect();
    order.sort_by(|&a, &b| strength(b).total_cmp(&strength(a)));
    [70, 40].map(|count| {
        let mut classes = vec![0.0; HandClass::COUNT];
        for class in &order[..count] {
            classes[class.index()] = 1.0;
        }
        classes
    })
}

fn against_engine(
    board: &str,
    pot: f64,
    stack: f64,
    turns: usize,
    rivers: usize,
    iterations: u32,
) -> Result<(), Box<dyn Error>> {
    let cards = parse_cards(board)?;
    let ranges = two_ranges();
    let range = |at: usize| -> Range {
        let classes = HandClass::all().filter(|class| ranges[at][class.index()] > 0.0);
        let names: Vec<String> = classes.map(|class| class.to_string()).collect();
        names
            .join(",")
            .parse()
            .expect("클래스 이름은 레인지 문법에 맞다")
    };
    let solution = solve(&SpotConfig {
        board: cards.clone(),
        oop_range: range(0),
        ip_range: range(1),
        starting_pot: pot,
        effective_stack: stack,
        previous_aggressor: Some(Player::Ip),
        bet_tree: BetTree::reduced(),
        target_exploitability: 0.0005,
        threads: 2,
        ..SpotConfig::default()
    })?;
    let mean = |player| {
        let evs = solution.root_evs(player);
        let weight = |combo: &RootEv| f64::from(combo.weight) * combo.opponent_reach;
        let total: f64 = evs.iter().map(weight).sum();
        let value = |combo: &RootEv| weight(combo) * combo.ev.unwrap_or(0.0);
        evs.iter().map(value).sum::<f64>() / total
    };
    println!("{board} 팟 {pot}bb 남은 칩 {stack}bb");
    println!(
        "  엔진: 얻은 팟 {:.2}% / {:.2}%, exploitability {:.3}%, {:.1}초",
        100.0 * mean(Player::Oop) / pot,
        100.0 * mean(Player::Ip) / pot,
        100.0 * solution.exploitability(),
        solution.solve_time().as_secs_f64()
    );
    for seed in if turns + rivers == 0 { 1..2 } else { 1..4 } {
        let started = Instant::now();
        let game = Game::new(&Setup {
            board: &cards,
            pot,
            stack,
            before: Some(1),
            ranges: ranges.iter().map(|range| by_combo(range)).collect(),
            turns,
            rivers,
            seed,
        });
        let (_, outcome) = game.run(iterations);
        println!(
            "  여기: 보드 {:?}개, 결정의 행동 {:?}, {:.0}MB, {:.1}초",
            game.counts,
            game.rows,
            game.bytes() as f64 / 1e6,
            started.elapsed().as_secs_f64()
        );
        outcome.print(pot);
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match &args[..] {
        ["check"] => against_engine("Ks7d2c5h", 6.0, 8.0, 0, 0, 300),
        ["sample", turns, rivers] => {
            against_engine("Ks7d2c", 6.0, 8.0, turns.parse()?, rivers.parse()?, 200)
        }
        ["solve", spots, flops, turns, rivers, iterations, threads] => solve_spots(
            spots,
            flops.parse()?,
            [turns.parse()?, rivers.parse()?],
            iterations.parse()?,
            threads.parse()?,
        ),
        _ => Err("사용법: three_way_flop check | sample <턴 수> <리버 수> | solve <상황 파일> <플랍 수> <턴 수> <리버 수> <반복> <스레드 수>".into()),
    }
}

/// 상황 파일은 `{"path", "pot", "stack", "before", "reach", "ranges": [[169개] × 3]}`의 목록이다.
/// `ranges`는 플랍에서 행동하는 순서이고 `before`는 그 순서에서 마지막으로 올린 자리다.
fn solve_spots(
    spots: &str,
    flops: usize,
    [turns, rivers]: [usize; 2],
    iterations: u32,
    threads: usize,
) -> Result<(), Box<dyn Error>> {
    let spots: Vec<Value> = serde_json::from_slice(&std::fs::read(spots)?)?;
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()?;
    // 목록을 고르게 건너뛰며 고른다.
    let list = representative_flops(FlopList::Thirty);
    let chosen: Vec<usize> = (0..flops).map(|at| at * list.len() / flops).collect();
    for spot in &spots {
        let number = |key: &str| spot[key].as_f64().ok_or("수가 없다");
        let (pot, stack) = (number("pot")?, number("stack")?);
        let ranges: Vec<Vec<f64>> = spot["ranges"]
            .as_array()
            .ok_or("레인지가 없다")?
            .iter()
            .map(|range| {
                let range = range.as_array().into_iter().flatten();
                by_combo(&range.filter_map(Value::as_f64).collect::<Vec<_>>())
            })
            .collect();
        let before = spot["before"].as_u64().map(|at| at as usize);
        let one = |&at: &usize| {
            let started = Instant::now();
            let game = Game::new(&Setup {
                board: &list[at].cards,
                pot,
                stack,
                before,
                ranges: ranges.clone(),
                turns,
                rivers,
                seed: at as u64 + 1,
            });
            let (_, outcome) = game.run(iterations);
            let cards: String = list[at].cards.iter().map(ToString::to_string).collect();
            let line = json!({
                "path": spot["path"], "flop": cards, "flop_weight": list[at].weight, "pot": pot,
                "stack": stack, "megabytes": game.bytes() / 1_000_000,
                "seconds": started.elapsed().as_secs_f64(), "weight": outcome.weight,
                "equity": outcome.equity, "value": outcome.value, "best": outcome.best,
            });
            println!("{line}");
        };
        pool.install(|| chosen.par_iter().for_each(one));
    }
    Ok(())
}
