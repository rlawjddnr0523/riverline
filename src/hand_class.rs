//! 핸드 클래스 169종의 고정 순서와 표기.
//!
//! 순서는 13×13 레인지 매트릭스를 왼쪽 위(`AA`)부터 가로로 읽은 것이다. 행과 열은 `A`에서 `2`
//! 순이고, 대각선은 페어, 오른쪽 위는 수티드, 왼쪽 아래는 오프수트다. 그래서 인덱스는
//! `행 * 13 + 열`이고 `AA`, `AKs`, …, `A2s`, `AKo`, `KK` 순이다.

use std::fmt;
use std::str::FromStr;

use crate::card::{Card, RANKS, SUITS};
use crate::combo::Combo;
use crate::range::parse_hand_class;

/// 수트를 구분하지 않고 묶은 홀카드 종류. 예: `AA`, `AKs`, `AKo`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct HandClass(u8);

impl HandClass {
    pub const COUNT: usize = RANKS.len() * RANKS.len();

    pub fn from_index(index: usize) -> Option<HandClass> {
        (index < HandClass::COUNT).then_some(HandClass(index as u8))
    }

    pub fn index(self) -> usize {
        usize::from(self.0)
    }

    /// 169종 전부를 인덱스 순으로.
    pub fn all() -> impl Iterator<Item = HandClass> {
        (0..HandClass::COUNT as u8).map(HandClass)
    }

    /// 랭크는 0(2)부터 12(A)까지이고 `high >= low`다. 페어면 `suited`는 쓰지 않는다.
    pub(crate) fn from_ranks(high: usize, low: usize, suited: bool) -> HandClass {
        let top = RANKS.len() - 1;
        let (row, column) = if suited && high != low {
            (top - high, top - low)
        } else {
            (top - low, top - high)
        };
        HandClass((row * RANKS.len() + column) as u8)
    }

    /// (높은 랭크, 낮은 랭크, 수티드 여부). 페어의 수티드 여부는 `false`다.
    fn ranks(self) -> (usize, usize, bool) {
        let (row, column) = (self.index() / RANKS.len(), self.index() % RANKS.len());
        let top = RANKS.len() - 1;
        let (a, b) = (top - row, top - column);
        (a.max(b), a.min(b), row < column)
    }

    /// 이 클래스에 속한 콤보의 수. 페어 6, 수티드 4, 오프수트 12.
    pub fn combo_count(self) -> usize {
        match self.ranks() {
            (high, low, _) if high == low => 6,
            (_, _, true) => 4,
            (_, _, false) => 12,
        }
    }

    pub fn combos(self) -> impl Iterator<Item = Combo> {
        let (high, low, suited) = self.ranks();
        combos_of(high, low, (high != low).then_some(suited))
    }
}

/// 두 랭크로 만드는 콤보. `suited`가 `None`이면 수티드와 오프수트를 모두 낸다.
///
/// 페어가 아니면 높은 카드의 수트, 낮은 카드의 수트 순으로 늘어놓는다.
pub(crate) fn combos_of(
    high: usize,
    low: usize,
    suited: Option<bool>,
) -> impl Iterator<Item = Combo> {
    let card = |rank: usize, suit: usize| Card::from_index(rank * SUITS.len() + suit);
    (0..SUITS.len())
        .flat_map(move |a| (0..SUITS.len()).map(move |b| (a, b)))
        .filter(move |&(a, b)| {
            // 페어는 두 수트의 순서를 바꿔도 같은 콤보다.
            if high == low {
                a < b
            } else {
                suited.is_none_or(|suited| (a == b) == suited)
            }
        })
        .filter_map(move |(a, b)| Combo::new(card(high, a)?, card(low, b)?))
}

impl From<Combo> for HandClass {
    fn from(combo: Combo) -> HandClass {
        // 카드 인덱스 순이라 뒤의 카드가 랭크도 같거나 높다.
        let [low, high] = combo.cards();
        HandClass::from_ranks(
            usize::from(high.rank()),
            usize::from(low.rank()),
            high.suit() == low.suit(),
        )
    }
}

/// `AA`, `AKs`, `AKo` 꼴로 쓴다.
impl fmt::Display for HandClass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (high, low, suited) = self.ranks();
        let shape = match (high == low, suited) {
            (true, _) => "",
            (false, true) => "s",
            (false, false) => "o",
        };
        write!(f, "{}{}{shape}", RANKS[high] as char, RANKS[low] as char)
    }
}

impl fmt::Debug for HandClass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "HandClass({self})")
    }
}

/// 핸드 클래스 표기가 잘못됐을 때의 오류.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ParseHandClassError {
    text: String,
}

impl fmt::Display for ParseHandClassError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "잘못된 핸드 클래스 표기: {:?}", self.text)
    }
}

impl std::error::Error for ParseHandClassError {}

/// 클래스 하나를 뜻하는 표기만 읽는다. 수트를 정하지 않은 `AK`는 두 클래스라 오류다.
impl FromStr for HandClass {
    type Err = ParseHandClassError;

    fn from_str(text: &str) -> Result<HandClass, ParseHandClassError> {
        parse_hand_class(text).ok_or_else(|| ParseHandClassError { text: text.into() })
    }
}
