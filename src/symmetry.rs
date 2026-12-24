//! 수트만 다른 카드 묶기.
//!
//! 지금까지 깔린 보드와 두 레인지(가중치 포함)를 모두 그대로 두는 수트 순열이 있으면, 그 순열로
//! 서로 옮겨지는 다음 카드들은 콤보의 수트만 바꾼 같은 게임이다. 그중 한 장만 계산하고, 나머지
//! 카드의 값은 콤보 칸을 바꿔 끼워 얻는다.
//!
//! 순열은 깔린 카드 하나하나를 그대로 두어야 다음 스트리트까지 남는다. 그래서 턴이 깔릴 때마다
//! 남는 순열이 줄어든다.

use std::sync::Arc;

use crate::board::unseen;
use crate::card::{Card, CardSet};
use crate::combo::Combo;
use crate::spot::Player;
use crate::tree::Layout;

/// 수트 순열. 수트 `s`를 `self.0[s]`로 바꾼다.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Suits([u8; 4]);

impl Suits {
    pub(crate) const UNCHANGED: Suits = Suits([0, 1, 2, 3]);

    /// 순열 24개 전부.
    fn all() -> impl Iterator<Item = Suits> {
        (0..256u32)
            .map(|code| [6, 4, 2, 0].map(|shift| (code >> shift & 3) as u8))
            .filter(|suits| (0..4).all(|suit| suits.contains(&suit)))
            .map(Suits)
    }

    pub(crate) fn card(self, card: Card) -> Card {
        let index = usize::from(card.rank()) * 4 + usize::from(self.0[usize::from(card.suit())]);
        Card::from_index(index).expect("랭크와 수트가 범위 안이다")
    }

    pub(crate) fn cards(self, cards: CardSet) -> CardSet {
        (0..52)
            .filter_map(Card::from_index)
            .filter(|&card| cards.contains(card))
            .map(|card| self.card(card))
            .collect()
    }

    fn combo(self, combo: Combo) -> Combo {
        let [low, high] = combo.cards().map(|card| self.card(card));
        Combo::new(low, high).expect("순열은 서로 다른 카드를 서로 다른 카드로 바꾼다")
    }

    /// `first`를 먼저 적용하고 `self`를 적용하는 순열.
    pub(crate) fn after(self, first: Suits) -> Suits {
        Suits(first.0.map(|suit| self.0[usize::from(suit)]))
    }
}

/// 계산한 대표 카드의 값을 다른 카드의 값으로 바꾸는 방법.
pub(crate) struct Mirror {
    /// 다른 카드를 대표 카드로 바꾸는 수트 순열. 보드와 두 레인지는 그대로 둔다.
    pub(crate) suits: Suits,
    /// 플레이어마다, 값 배열의 칸마다, 그 콤보의 수트를 `suits`로 바꾼 콤보의 칸.
    slots: [Vec<usize>; 2],
}

impl Mirror {
    /// `player`의 값 배열의 칸마다, 그 콤보의 수트를 `suits`로 바꾼 콤보의 칸.
    pub(crate) fn slots(&self, player: Player) -> &[usize] {
        &self.slots[player.index()]
    }
}

/// 다음에 깔릴 수 있는 카드 하나를 어떻게 계산하는지.
#[derive(Clone)]
pub(crate) struct Deal {
    /// 이 카드의 값을 얻을 대표 카드의 순번. [`Runouts::computed`]의 인덱스다.
    pub(crate) computed: usize,
    /// 대표 카드 자신이면 `None`.
    pub(crate) mirror: Option<Arc<Mirror>>,
}

/// 같은 수의 카드가 더 깔린 대표 보드들.
#[derive(Clone, Copy, Default)]
pub(crate) struct Boards {
    pub(crate) count: usize,
    /// 플레이어마다, 이 보드들에서 쓰는 값 배열의 길이를 모두 더한 것.
    pub(crate) widths: [usize; 2],
}

impl Boards {
    fn add(&mut self, other: Boards) {
        self.count += other.count;
        for (width, other) in self.widths.iter_mut().zip(other.widths) {
            *width += other;
        }
    }
}

/// 앞으로 깔릴 카드들의 구성. 트리와 보드는 여기의 대표 카드만 만든다.
pub(crate) struct Runouts {
    /// 플레이어마다, 이 보드에서 쓰는 값 배열의 길이.
    widths: [usize; 2],
    /// 다음 카드마다 하나씩, [`unseen`] 순서다. 리버 보드면 비어 있다.
    pub(crate) deals: Vec<Deal>,
    /// 대표 카드와 그 뒤의 구성. 카드 인덱스 순이다.
    pub(crate) computed: Vec<(Card, Runouts)>,
}

impl Runouts {
    /// `board`는 루트의 보드이고, `ranges`는 보드와 겹치는 콤보를 뺀 두 레인지다.
    pub(crate) fn new(board: CardSet, layout: &Layout, ranges: [&[(Combo, f32)]; 2]) -> Runouts {
        let weights = ranges.map(|range| {
            let mut weights = vec![0.0; Combo::COUNT];
            for &(combo, weight) in range {
                weights[combo.index()] = weight;
            }
            weights
        });
        let group: Vec<Arc<Mirror>> = Suits::all()
            .filter(|&suits| {
                suits.cards(board) == board
                    && ranges.iter().zip(&weights).all(|(range, weights)| {
                        range
                            .iter()
                            .all(|&(combo, weight)| weights[suits.combo(combo).index()] == weight)
                    })
            })
            .map(|suits| {
                let slots = [Player::Oop, Player::Ip].map(|player| {
                    let moved = |&combo| layout.slot(player, suits.combo(combo));
                    let slots = layout.combos(player).iter().map(moved);
                    slots
                        .collect::<Option<_>>()
                        .expect("이 순열은 레인지의 콤보를 레인지의 콤보로 옮긴다")
                });
                Arc::new(Mirror { suits, slots })
            })
            .collect();
        Runouts::after(board, layout, &group)
    }

    /// `group`은 `board`까지 깔린 카드와 두 레인지를 그대로 두는 순열 전체다.
    fn after(board: CardSet, layout: &Layout, group: &[Arc<Mirror>]) -> Runouts {
        let mut runouts = Runouts {
            widths: [Player::Oop, Player::Ip].map(|player| layout.width_on(board, player)),
            deals: Vec::new(),
            computed: Vec::new(),
        };
        if board.len() == 5 {
            return runouts;
        }
        for card in unseen(board) {
            // 서로 옮겨지는 카드 중 인덱스가 가장 작은 것이 대표다.
            let mirror = group
                .iter()
                .min_by_key(|mirror| mirror.suits.card(card))
                .expect("아무것도 바꾸지 않는 순열은 항상 있다");
            let representative = mirror.suits.card(card);
            if representative == card {
                runouts.deals.push(Deal {
                    computed: runouts.computed.len(),
                    mirror: None,
                });
                let mut next = board;
                next.insert(card);
                let keeps_card: Vec<Arc<Mirror>> = group
                    .iter()
                    .filter(|mirror| mirror.suits.card(card) == card)
                    .cloned()
                    .collect();
                runouts
                    .computed
                    .push((card, Runouts::after(next, layout, &keeps_card)));
            } else {
                let computed = runouts
                    .computed
                    .binary_search_by_key(&representative, |&(card, _)| card)
                    .expect("대표 카드는 인덱스가 작아 먼저 나온다");
                runouts.deals.push(Deal {
                    computed,
                    mirror: Some(Arc::clone(mirror)),
                });
            }
        }
        runouts
    }

    /// 더 깔린 카드의 수마다, 그만큼 깔린 대표 보드들. 0장은 이 보드 자신 하나다.
    pub(crate) fn boards(&self) -> [Boards; 3] {
        let own = Boards {
            count: 1,
            widths: self.widths,
        };
        let mut boards = [own, Boards::default(), Boards::default()];
        for (_, next) in &self.computed {
            let [next, after, _] = next.boards();
            boards[1].add(next);
            boards[2].add(after);
        }
        boards
    }
}
