//! 카드를 실제로 나눠 주고 전략대로 두어 보는 모의 실험.
//!
//! 풀이는 넷부터 상대끼리의 카드 겹침을 무시한다([`RivalOverlap::Ignored`](super::RivalOverlap::Ignored)).
//! 여기서는 52장에서 겹치지 않게 나눠 주므로 그 어림이 없다. 끝나는 곳의 몫은 풀이와 똑같이 핸드 클래스의
//! 승률로 어림한 값을 쓴다. 그래서 풀이의 값과 다르다면 카드 겹침 때문이다.
//!
//! # 혼자 전략을 바꿔 더 벌 수 있는 양
//!
//! 고르는 표본에서 자리마다 상대의 전략을 두고 가장 많이 번 행동을 고른 다음, 재는 표본에서 그 행동이
//! 원래 전략보다 얼마나 더 버는지 잰다. 재는 표본의 값은 실제로 할 수 있는 전략 하나가 버는 양이라 진짜
//! 값보다 평균적으로 클 수 없다. 고르는 표본에서 그대로 잰 값은 우연히 잘 맞은 행동을 고르므로 진짜 값보다
//! 평균적으로 작을 수 없다. 진짜 값은 둘 사이에 있고, 표본이 많을수록 사이가 좁아진다.
//!
//! # 한 판의 계산
//!
//! 행동까지 뽑으면 오차가 크다. 나눠 준 패마다 트리를 따라가며 행동의 빈도를 곱한다. 거의 오지 않는 가지는
//! 끝까지 따라가면 느리므로, 확률이 `min_weight`보다 작아지면 그 비율만큼만 살리고 살린 것의 확률을
//! `min_weight`로 올린다. 평균은 바뀌지 않는다.

use rayon::prelude::*;

use super::{CLASSES, Index, Next, TableGame, flop_order};
use crate::card::Card;
use crate::combo::Combo;
use crate::flop_search::Random;
use crate::hand_class::HandClass;
use crate::preflop::{PreflopAction, PreflopError, PreflopStrategy};

const CARDS: usize = 52;
/// 표본을 나누는 묶음의 수. 스레드 수와 상관없이 결과가 같도록 고정한다.
const PARTS: u64 = 12;
/// 고르는 표본에서 한 번도 오지 않아 원래 전략을 그대로 쓰는 곳.
const UNSEEN: u8 = u8::MAX;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct TableTrialConfig {
    /// 고르는 표본과 재는 표본이 저마다 나눠 주는 판의 수. 묶음 12개로 나누어떨어지게 올린다.
    pub deals: u64,
    pub seed: u64,
    /// 상대들이 여기까지 올 확률이 이보다 작은 가지는 일부만 따라간다. 0이면 모두 따라간다. 아홉 명 10bb에서
    /// 0.001을 0.1로 올리면 표준 오차는 그대로인데 여덟 배 빨라졌다.
    pub min_weight: f64,
}

impl Default for TableTrialConfig {
    fn default() -> TableTrialConfig {
        TableTrialConfig {
            deals: 1_000_000,
            seed: 1,
            min_weight: 0.1,
        }
    }
}

/// 표본으로 잰 평균과 그 표준 오차.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Estimate {
    pub mean: f64,
    pub error: f64,
}

/// 한 자리의 모의 실험 결과. 모두 한 판 평균(bb)이다.
#[derive(Clone, PartialEq, Debug)]
pub struct SeatTrial {
    pub average_ev: Estimate,
    /// 이 자리만 고르는 표본에서 고른 행동으로 바꿔, 재는 표본에서 더 번 양.
    pub gain: Estimate,
    /// 고르는 표본에서 그대로 잰 양. 부푼 값이다.
    pub chosen_gain: f64,
    /// `gain`을 결정과 핸드 클래스로 나눈 것. 모두 더하면 `gain`이다. 큰 것부터다.
    pub leaks: Vec<Leak>,
}

/// 결정 하나에서 핸드 클래스 하나가 행동을 바꿔 더 번 양.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Leak {
    /// [`TableGame::decisions`]의 번호.
    pub decision: usize,
    pub class: HandClass,
    /// 바꿔서 하는 행동. 결정의 `actions`의 번호다.
    pub action: usize,
    pub gain: f64,
}

impl TableGame {
    /// 카드를 실제로 나눠 주고 모두 `strategy`를 쓸 때의 손익과, 자리마다 혼자 바꿔 더 벌 수 있는 양을 잰다.
    /// 순서는 [`TableGame::seats`]다. 결과는 스레드 수와 무관하다.
    ///
    /// # Panics
    ///
    /// `deals`가 0이거나 `min_weight`가 0 이상 1 이하가 아니면 패닉한다.
    pub fn trial(
        &self,
        strategy: &PreflopStrategy,
        config: &TableTrialConfig,
    ) -> Result<Vec<SeatTrial>, PreflopError> {
        self.check_shape(strategy)?;
        assert!(config.deals > 0, "나눠 줄 판이 있어야 한다");
        assert!((0.0..=1.0).contains(&config.min_weight), "확률이어야 한다");
        let trial = Trial::new(self, strategy, config);
        Ok((0..self.seats.len()).map(|hero| trial.seat(hero)).collect())
    }

    /// `hero`가 `rivals`와 남아 끝났을 때 팟에서 얻는 몫. `classes`는 자리마다의 핸드 클래스다.
    fn share(&self, all_in: bool, hero: Index, rivals: &[Index], classes: &[usize]) -> f64 {
        let own = classes[hero];
        let order = |index: Index| flop_order(self.seats, self.seats[index]);
        match *rivals {
            [] => 1.0,
            [rival] => {
                let shares = if all_in {
                    &self.shares.all_in
                } else {
                    &self.shares.flop[usize::from(order(hero) > order(rival))]
                };
                shares[classes[rival]][own]
            }
            [first, second] => {
                let three = self.shares.three.as_ref().expect("셋이 앉았다");
                let shares = if all_in {
                    &three.all_in
                } else {
                    let last = if order(hero) > order(first).max(order(second)) {
                        0
                    } else if order(first) > order(second) {
                        1
                    } else {
                        2
                    };
                    &three.flop[last]
                };
                let (a, b) = (classes[first], classes[second]);
                // 풀이의 표에는 두 상대가 그 패를 들 확률이 곱해져 있다.
                f64::from(shares[own][a][b]) / f64::from(three.deals[own][a][b])
            }
            _ => unreachable!("셋까지만 남는다"),
        }
    }
}

/// 끝나는 곳 하나를 자리 번호로 적은 것.
struct Finish {
    pot: f64,
    left: Vec<Index>,
}

struct Trial<'a> {
    game: &'a TableGame,
    strategy: &'a PreflopStrategy,
    config: &'a TableTrialConfig,
    /// 결정마다의 자리.
    seats: Vec<Index>,
    finishes: Vec<Finish>,
    /// 카드 두 장의 핸드 클래스.
    classes: Vec<[usize; CARDS]>,
}

/// 두 표본.
#[derive(Clone, Copy)]
enum Half {
    Choose,
    Measure,
}

/// 원래 전략을 쓸 때와 고른 행동을 할 때의 값.
#[derive(Clone, Copy, Default)]
struct Pair {
    average: f64,
    best: f64,
}

/// 표본의 합과 제곱의 합.
#[derive(Clone, Copy, Default)]
struct Tally {
    count: f64,
    sum: f64,
    squares: f64,
}

impl Tally {
    fn add(&mut self, value: f64) {
        self.count += 1.0;
        self.sum += value;
        self.squares += value * value;
    }

    fn merge(self, other: Tally) -> Tally {
        Tally {
            count: self.count + other.count,
            sum: self.sum + other.sum,
            squares: self.squares + other.squares,
        }
    }

    fn estimate(self) -> Estimate {
        let mean = self.sum / self.count;
        let variance = (self.squares / self.count - mean * mean).max(0.0);
        Estimate {
            mean,
            error: (variance / self.count).sqrt(),
        }
    }
}

/// 섞은 카드. 앞에서부터 두 장씩 자리마다 나눠 준다.
struct Deck {
    cards: [usize; CARDS],
    random: Random,
}

impl Deck {
    fn new(random: Random) -> Deck {
        Deck {
            cards: std::array::from_fn(|card| card),
            random,
        }
    }

    /// 앞의 `count`장을 새로 뽑는다. 이미 섞인 데서 다시 뽑아도 고르다.
    fn draw(&mut self, count: usize) -> &[usize] {
        for at in 0..count {
            let other = at + self.random.below(CARDS - at);
            self.cards.swap(at, other);
        }
        &self.cards[..count]
    }
}

/// `hero`의 시점에서 본 한 판.
struct Hand<'a> {
    hero: Index,
    classes: &'a [usize],
    /// 드문 가지를 살릴지 고르는 난수.
    random: &'a mut Random,
}

/// 고르는 표본에서 모은 합. 칸은 `클래스 * 폭 + 번호`다.
struct Sums {
    /// 결정마다, 상대들이 여기까지 올 확률.
    arrive: Vec<f64>,
    /// 끝나는 곳마다, 상대들이 여기까지 올 확률에 손익을 곱한 것.
    settled: Vec<f64>,
}

impl<'a> Trial<'a> {
    fn new(
        game: &'a TableGame,
        strategy: &'a PreflopStrategy,
        config: &'a TableTrialConfig,
    ) -> Trial<'a> {
        let card = |index| Card::from_index(index).expect("52 미만이다");
        let class = |a, b| Combo::new(card(a), card(b)).map_or(0, |c| HandClass::from(c).index());
        Trial {
            game,
            strategy,
            config,
            seats: game.decisions.iter().map(|d| game.index(d.seat)).collect(),
            finishes: game
                .ends
                .iter()
                .map(|end| Finish {
                    pot: end.put.iter().sum(),
                    left: end.left.iter().map(|&seat| game.index(seat)).collect(),
                })
                .collect(),
            classes: (0..CARDS)
                .map(|a| std::array::from_fn(|b| class(a, b)))
                .collect(),
        }
    }

    fn seat(&self, hero: Index) -> SeatTrial {
        let sums = self.choose(hero);
        let (choices, chosen_gain) = self.best_choices(hero, &sums);
        drop(sums);
        self.measure(hero, &choices, chosen_gain)
    }

    /// 묶음 하나의 판마다 `play`를 부른다. 같은 묶음의 패는 어느 자리에서 보아도 같다.
    fn deal(&self, half: Half, part: u64, hero: Index, mut play: impl FnMut(&mut Hand)) {
        let half = match half {
            Half::Choose => 0,
            Half::Measure => 1,
        };
        let stream = |kind: u64| {
            let mut state = self.config.seed;
            for word in [half, part, kind] {
                state = Random(state ^ word).next();
            }
            Random(state)
        };
        let mut deck = Deck::new(stream(0));
        let mut random = stream(1 + hero as u64);
        let players = self.game.seats.len();
        let mut classes = vec![0; players];
        for _ in 0..self.config.deals.div_ceil(PARTS) {
            let cards = deck.draw(2 * players);
            for (class, &[a, b]) in classes.iter_mut().zip(cards.as_chunks::<2>().0) {
                *class = self.classes[a][b];
            }
            play(&mut Hand {
                hero,
                classes: &classes,
                random: &mut random,
            });
        }
    }

    /// 드문 가지면 일부만 살린다. 살리지 않으면 0이다.
    fn thin(&self, weight: f64, random: &mut Random) -> f64 {
        let least = self.config.min_weight;
        if weight >= least {
            return weight;
        }
        let unit = (random.next() >> 11) as f64 / (1u64 << 53) as f64;
        if unit * least < weight { least } else { 0.0 }
    }

    /// 끝난 곳에서 `hero`의 손익.
    fn profit(&self, end: usize, hand: &Hand) -> f64 {
        let finish = &self.finishes[end];
        let put = self.game.ends[end].put[hand.hero];
        if !finish.left.contains(&hand.hero) {
            return -put;
        }
        let mut rivals = [0; 2];
        let mut count = 0;
        for &index in finish.left.iter().filter(|&&index| index != hand.hero) {
            rivals[count] = index;
            count += 1;
        }
        let all_in = self.game.ends[end].all_in;
        let share = self
            .game
            .share(all_in, hand.hero, &rivals[..count], hand.classes);
        finish.pot * share - put
    }

    fn choose(&self, hero: Index) -> Sums {
        let (decisions, ends) = (self.game.decisions.len(), self.game.ends.len());
        let parts: Vec<Sums> = (0..PARTS)
            .into_par_iter()
            .map(|part| {
                let mut sums = Sums {
                    arrive: vec![0.0; CLASSES * decisions],
                    settled: vec![0.0; CLASSES * ends],
                };
                self.deal(Half::Choose, part, hero, |hand| {
                    self.record(Next::Decision(0), 1.0, hand, &mut sums);
                });
                sums
            })
            .collect();
        parts
            .into_iter()
            .reduce(|mut all, part| {
                let add = |all: &mut [f64], part: &[f64]| {
                    all.iter_mut()
                        .zip(part)
                        .for_each(|(all, part)| *all += part);
                };
                add(&mut all.arrive, &part.arrive);
                add(&mut all.settled, &part.settled);
                all
            })
            .expect("묶음이 있다")
    }

    /// 상대들이 올 확률이 `weight`인 곳부터 `sums`에 모은다. 자기의 행동은 모두 따라간다.
    fn record(&self, node: Next, weight: f64, hand: &mut Hand, sums: &mut Sums) {
        let own = hand.classes[hand.hero];
        let index = match node {
            Next::Decision(index) => index,
            Next::End(end) => {
                sums.settled[own * self.finishes.len() + end] += weight * self.profit(end, hand);
                return;
            }
        };
        let seat = self.seats[index];
        let next = &self.game.next[index];
        if seat == hand.hero {
            sums.arrive[own * self.seats.len() + index] += weight;
            for (&next, action) in next.iter().zip(&self.game.decisions[index].actions) {
                // 폴드하면 낸 칩을 잃는다. `arrive`로 안다.
                if *action != PreflopAction::Fold {
                    self.record(next, weight, hand, sums);
                }
            }
            return;
        }
        for (&next, frequencies) in next.iter().zip(&self.strategy.frequencies[index]) {
            let weight = self.thin(weight * frequencies[hand.classes[seat]], hand.random);
            if weight > 0.0 {
                self.record(next, weight, hand, sums);
            }
        }
    }

    /// 모은 합에서 결정마다 가장 많이 번 행동과, 그 표본에서 그대로 잰 더 번 양.
    fn best_choices(&self, hero: Index, sums: &Sums) -> (Vec<u8>, f64) {
        let mut choices = vec![UNSEEN; CLASSES * self.seats.len()];
        let gain: f64 = choices
            .par_chunks_mut(self.seats.len())
            .enumerate()
            .map(|(class, choices)| {
                let value = self.back_up(Next::Decision(0), hero, class, sums, choices);
                value.best - value.average
            })
            .collect::<Vec<f64>>()
            .iter()
            .sum();
        let deals = self.config.deals.div_ceil(PARTS) * PARTS;
        (choices, gain / deals as f64)
    }

    fn back_up(
        &self,
        node: Next,
        hero: Index,
        class: usize,
        sums: &Sums,
        choices: &mut [u8],
    ) -> Pair {
        let index = match node {
            Next::Decision(index) => index,
            Next::End(end) => {
                let value = sums.settled[class * self.finishes.len() + end];
                return Pair {
                    average: value,
                    best: value,
                };
            }
        };
        let decision = &self.game.decisions[index];
        let is_own = self.seats[index] == hero;
        let arrive = sums.arrive[class * self.seats.len() + index];
        if is_own && arrive == 0.0 {
            return Pair::default();
        }
        let mut total = Pair::default();
        let mut best = (f64::NEG_INFINITY, UNSEEN);
        for (action, &next) in self.game.next[index].iter().enumerate() {
            if !is_own {
                let child = self.back_up(next, hero, class, sums, choices);
                total.average += child.average;
                total.best += child.best;
                continue;
            }
            let child = if decision.actions[action] == PreflopAction::Fold {
                let lost = -decision.put[hero] * arrive;
                Pair {
                    average: lost,
                    best: lost,
                }
            } else {
                self.back_up(next, hero, class, sums, choices)
            };
            total.average += self.strategy.frequencies[index][action][class] * child.average;
            if child.best > best.0 {
                best = (child.best, action as u8);
            }
        }
        if is_own {
            total.best = best.0;
            choices[index] = best.1;
        }
        total
    }

    fn measure(&self, hero: Index, choices: &[u8], chosen_gain: f64) -> SeatTrial {
        let cells = choices.len();
        let parts: Vec<(Tally, Tally, Vec<f64>)> = (0..PARTS)
            .into_par_iter()
            .map(|part| {
                let (mut evs, mut gains) = (Tally::default(), Tally::default());
                let mut leaks = vec![0.0; cells];
                self.deal(Half::Measure, part, hero, |hand| {
                    let value =
                        self.play(Next::Decision(0), 1.0, hand, choices, Some(&mut leaks[..]));
                    evs.add(value.average);
                    gains.add(value.best - value.average);
                });
                (evs, gains, leaks)
            })
            .collect();
        let (evs, gains, leaks) = parts
            .into_iter()
            .reduce(|(evs, gains, mut leaks), part| {
                leaks.iter_mut().zip(part.2).for_each(|(a, b)| *a += b);
                (evs.merge(part.0), gains.merge(part.1), leaks)
            })
            .expect("묶음이 있다");
        let mut leaks: Vec<Leak> = leaks
            .into_iter()
            .enumerate()
            .filter(|&(_, gain)| gain != 0.0)
            .map(|(cell, gain)| Leak {
                decision: cell % self.seats.len(),
                class: HandClass::from_index(cell / self.seats.len()).expect("169 미만이다"),
                action: usize::from(choices[cell]),
                gain: gain / gains.count,
            })
            .collect();
        leaks.sort_by(|a, b| b.gain.total_cmp(&a.gain));
        SeatTrial {
            average_ev: evs.estimate(),
            gain: gains.estimate(),
            chosen_gain,
            leaks,
        }
    }

    /// 한 판에서 `hero`의 값. 상대들이 올 확률로 가중한다. `leaks`는 고른 행동만으로 온 곳에서만 준다.
    ///
    /// 고른 행동만 하며 지나는 결정마다, 거기서 한 번만 고른 행동을 하고 그 뒤는 원래대로 할 때 더 버는 양을
    /// `leaks`에 더한다. 모두 더하면 끝까지 고른 행동만 할 때 더 버는 양과 같다.
    fn play(
        &self,
        node: Next,
        weight: f64,
        hand: &mut Hand,
        choices: &[u8],
        mut leaks: Option<&mut [f64]>,
    ) -> Pair {
        let index = match node {
            Next::Decision(index) => index,
            Next::End(end) => {
                let value = weight * self.profit(end, hand);
                return Pair {
                    average: value,
                    best: value,
                };
            }
        };
        let seat = self.seats[index];
        let class = hand.classes[seat];
        let mut total = Pair::default();
        let actions = self.game.next[index]
            .iter()
            .zip(&self.strategy.frequencies[index]);
        if seat != hand.hero {
            for (&next, frequencies) in actions {
                let weight = self.thin(weight * frequencies[class], hand.random);
                if weight > 0.0 {
                    let child = self.play(next, weight, hand, choices, leaks.as_deref_mut());
                    total.average += child.average;
                    total.best += child.best;
                }
            }
            return total;
        }
        let decision = &self.game.decisions[index];
        let cell = class * self.seats.len() + index;
        let chosen = usize::from(choices[cell]);
        let mut chosen_average = None;
        for (action, (&next, frequencies)) in actions.enumerate() {
            let frequency = frequencies[class];
            let is_chosen = action == chosen;
            if frequency == 0.0 && !is_chosen {
                continue;
            }
            let child = if decision.actions[action] == PreflopAction::Fold {
                let lost = -weight * decision.put[hand.hero];
                Pair {
                    average: lost,
                    best: lost,
                }
            } else {
                let leaks = leaks.as_deref_mut().filter(|_| is_chosen);
                self.play(next, weight, hand, choices, leaks)
            };
            total.average += frequency * child.average;
            if is_chosen {
                total.best = child.best;
                chosen_average = Some(child.average);
            }
        }
        match (chosen_average, leaks) {
            (Some(chosen), Some(leaks)) => leaks[cell] += chosen - total.average,
            (None, _) => total.best = total.average,
            _ => {}
        }
        total
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 나눠 준 카드는 서로 다르고, 어느 자리에나 모든 카드가 고르게 간다.
    #[test]
    fn a_draw_has_no_repeats_and_no_favorites() {
        let mut deck = Deck::new(Random(3));
        let mut counts = [[0u32; CARDS]; 18];
        for _ in 0..52_000 {
            let cards = deck.draw(18);
            let seen = cards.iter().fold(0u64, |seen, card| seen | 1 << card);
            assert_eq!(seen.count_ones(), 18);
            for (counts, &card) in counts.iter_mut().zip(cards) {
                counts[card] += 1;
            }
        }
        // 칸마다 평균 1,000번, 표준 편차 31번쯤이다.
        for count in counts.iter().flatten() {
            assert!((840..1_160).contains(count), "{count}");
        }
    }
}
