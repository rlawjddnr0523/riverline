//! 카드 52장의 표현과 표기(`As`, `Kh` 등).

use std::fmt;
use std::str::FromStr;

pub(crate) const RANKS: &[u8; 13] = b"23456789TJQKA";
pub(crate) const SUITS: &[u8; 4] = b"cdhs";

/// 카드 한 장. 인덱스는 `랭크 * 4 + 수트`로 0..52이다.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct Card(u8);

impl Card {
    /// 인덱스(0..52)로 카드를 만든다.
    pub fn from_index(index: usize) -> Option<Card> {
        (index < 52).then_some(Card(index as u8))
    }

    pub fn index(self) -> usize {
        self.0 as usize
    }

    /// 0(2)부터 12(A)까지.
    pub fn rank(self) -> u8 {
        self.0 / 4
    }

    /// 0..4. 순서는 c, d, h, s이다.
    pub fn suit(self) -> u8 {
        self.0 % 4
    }
}

/// 카드 표기가 잘못됐을 때의 오류.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ParseCardError {
    text: String,
}

impl fmt::Display for ParseCardError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "잘못된 카드 표기: {:?}", self.text)
    }
}

impl std::error::Error for ParseCardError {}

impl FromStr for Card {
    type Err = ParseCardError;

    fn from_str(text: &str) -> Result<Card, ParseCardError> {
        let parsed = match *text.as_bytes() {
            [rank, suit] => RANKS
                .iter()
                .position(|&r| r == rank)
                .zip(SUITS.iter().position(|&s| s == suit)),
            _ => None,
        };
        match parsed {
            Some((rank, suit)) => Ok(Card((rank * 4 + suit) as u8)),
            None => Err(ParseCardError { text: text.into() }),
        }
    }
}

/// `Ks7d2c`처럼 붙여 쓴 카드 목록을 읽는다. 공백은 모두 무시한다.
pub fn parse_cards(text: &str) -> Result<Vec<Card>, ParseCardError> {
    let chars: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
    chars
        .chunks(2)
        .map(|pair| String::from_iter(pair).parse())
        .collect()
}

impl fmt::Display for Card {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let rank = RANKS[self.rank() as usize] as char;
        let suit = SUITS[self.suit() as usize] as char;
        write!(f, "{rank}{suit}")
    }
}

/// 카드 집합. 카드 인덱스를 비트 위치로 쓰는 52비트 비트마스크다.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default, Debug)]
pub struct CardSet(u64);

impl CardSet {
    pub fn insert(&mut self, card: Card) {
        self.0 |= 1 << card.0;
    }

    pub fn contains(self, card: Card) -> bool {
        self.0 & (1 << card.0) != 0
    }

    /// 카드 번호 순으로.
    pub fn iter(self) -> impl Iterator<Item = Card> {
        (0..52)
            .filter_map(Card::from_index)
            .filter(move |&card| self.contains(card))
    }

    pub fn len(self) -> usize {
        self.0.count_ones() as usize
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// 한 수트에 든 카드의 랭크 13비트 마스크(비트 0이 2, 비트 12가 A).
    pub(crate) fn suit_ranks(self, suit: u8) -> u16 {
        // 비트가 4칸 간격(랭크 * 4 + 수트)이므로 4비트마다 하나씩 모은다.
        let mut x = (self.0 >> suit) & 0x1_1111_1111_1111;
        x = (x | (x >> 3)) & 0x0303_0303_0303_0303;
        x = (x | (x >> 6)) & 0x000f_000f_000f_000f;
        x = (x | (x >> 12)) & 0x0000_00ff_0000_00ff;
        x = (x | (x >> 24)) & 0xffff;
        x as u16
    }
}

impl FromIterator<Card> for CardSet {
    fn from_iter<I: IntoIterator<Item = Card>>(cards: I) -> CardSet {
        let mut set = CardSet::default();
        for card in cards {
            set.insert(card);
        }
        set
    }
}
