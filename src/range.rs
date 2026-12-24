//! 레인지와 PioSOLVER 스타일 레인지 문자열 파서.
//!
//! 문자열은 쉼표로 구분한 항목의 목록이고, 항목은 `본문` 또는 `본문:가중치`다.
//!
//! | 본문 | 뜻 |
//! | --- | --- |
//! | `AA`, `AKs`, `AKo` | 핸드 클래스 |
//! | `AK` | `AKs`와 `AKo` |
//! | `QQ-99`, `A5s-A2s` | 두 끝을 포함한 범위 |
//! | `77+` | `77`부터 `AA`까지 |
//! | `ATs+` | 높은 카드는 두고 `ATs`부터 `AKs`까지 |
//! | `AsKh` | 콤보 하나 |

use std::fmt;
use std::str::FromStr;

use crate::card::{Card, RANKS};
use crate::combo::Combo;
use crate::hand_class::{HandClass, combos_of};

/// 콤보마다의 가중치(0~1). 가중치가 0인 콤보는 레인지에 없다.
#[derive(Clone, PartialEq, Debug)]
pub struct Range {
    /// 콤보 인덱스마다 하나.
    weights: Vec<f32>,
}

impl Range {
    /// 클래스마다 같은 가중치(0~1)를 준 레인지.
    pub(crate) fn from_classes(weight: impl Fn(HandClass) -> f32) -> Range {
        let mut range = Range::default();
        for class in HandClass::all() {
            for combo in class.combos() {
                range.weights[combo.index()] = weight(class);
            }
        }
        range
    }

    /// 콤보마다의 가중치(0~1)로 만든 레인지.
    pub(crate) fn from_combos(weight: impl Fn(Combo) -> f32) -> Range {
        let weights = (0..Combo::COUNT).map(|index| Combo::from_index(index).map_or(0.0, &weight));
        Range {
            weights: weights.collect(),
        }
    }

    /// 레인지에 없는 콤보는 0이다.
    pub fn weight(&self, combo: Combo) -> f32 {
        self.weights[combo.index()]
    }

    /// 가중치가 0보다 큰 콤보를 콤보 인덱스 순으로.
    pub fn iter(&self) -> impl Iterator<Item = (Combo, f32)> + '_ {
        self.weights
            .iter()
            .enumerate()
            .filter(|&(_, &weight)| weight > 0.0)
            .filter_map(|(index, &weight)| Some((Combo::from_index(index)?, weight)))
    }
}

impl Default for Range {
    /// 빈 레인지.
    fn default() -> Range {
        Range {
            weights: vec![0.0; Combo::COUNT],
        }
    }
}

/// 주어진 콤보를 모두 가중치 1로 담는다.
impl FromIterator<Combo> for Range {
    fn from_iter<I: IntoIterator<Item = Combo>>(combos: I) -> Range {
        let mut range = Range::default();
        for combo in combos {
            range.weights[combo.index()] = 1.0;
        }
        range
    }
}

impl FromStr for Range {
    type Err = ParseRangeError;

    fn from_str(text: &str) -> Result<Range, ParseRangeError> {
        let mut range = Range::default();
        // 가중치 0으로 적은 콤보도 다시 적으면 오류라서 따로 표시한다.
        let mut listed = [false; Combo::COUNT];
        let mut start = 0;
        for item in text.split(',') {
            let error = |part: &str, kind| ParseRangeError::new(text, start, item, part, kind);
            let (body, weight) = match item.split_once(':') {
                Some((body, weight)) => (body.trim(), Some(weight.trim())),
                None => (item.trim(), None),
            };
            if body.is_empty() {
                return Err(error(body, RangeErrorKind::EmptyItem));
            }
            let combos = expand(body).map_err(|(part, kind)| error(part, kind))?;
            let weight = match weight {
                Some(weight) => parse_weight(weight)
                    .ok_or_else(|| error(weight, RangeErrorKind::InvalidWeight(weight.into())))?,
                None => 1.0,
            };
            for combo in combos {
                if std::mem::replace(&mut listed[combo.index()], true) {
                    return Err(error(body, RangeErrorKind::DuplicateCombo(combo)));
                }
                range.weights[combo.index()] = weight;
            }
            start += item.len() + 1;
        }
        Ok(range)
    }
}

fn parse_weight(text: &str) -> Option<f32> {
    text.parse()
        .ok()
        .filter(|weight| (0.0..=1.0).contains(weight))
}

/// 본문에서 오류가 난 조각과 원인.
type ExpandError<'a> = (&'a str, RangeErrorKind);

/// 항목 본문이 뜻하는 콤보 목록.
fn expand(body: &str) -> Result<Vec<Combo>, ExpandError<'_>> {
    if let Some(combo) = parse_combo(body) {
        return combo
            .map(|combo| vec![combo])
            .ok_or((body, RangeErrorKind::SameCardCombo(body.into())));
    }

    let classes = if let Some((first, last)) = body.split_once('-') {
        let (first_text, last_text) = (first.trim(), last.trim());
        let first = parse_class(first_text)?;
        let last = parse_class(last_text)?;
        first
            .through(last)
            .ok_or((last_text, RangeErrorKind::MismatchedRange(body.into())))?
    } else if let Some(class) = body.strip_suffix('+') {
        parse_class(class)
            .map_err(|(part, kind)| match kind {
                // `AsKh+`처럼 `+`를 뗀 나머지가 엉뚱하면 적은 그대로를 보여 준다.
                RangeErrorKind::UnknownNotation(_) => {
                    (body, RangeErrorKind::UnknownNotation(body.into()))
                }
                kind => (part, kind),
            })?
            .plus()
    } else {
        vec![parse_class(body)?]
    };
    Ok(classes.into_iter().flat_map(ClassPattern::combos).collect())
}

/// `AsKh` 꼴이 아니면 `None`, 같은 카드 두 장이면 `Some(None)`.
fn parse_combo(text: &str) -> Option<Option<Combo>> {
    if text.len() != 4 || !text.is_ascii() {
        return None;
    }
    let first: Card = text[..2].parse().ok()?;
    let second: Card = text[2..].parse().ok()?;
    Some(Combo::new(first, second))
}

/// 문자열에 적은 핸드 클래스. `AK`처럼 수트를 정하지 않은 것은 수티드와 오프수트를 모두 뜻한다.
#[derive(Clone, Copy)]
struct ClassPattern {
    /// 랭크는 0(2)부터 12(A)까지이고 `high >= low`다. 같으면 페어다.
    high: usize,
    low: usize,
    /// `Some(true)`는 수티드, `Some(false)`는 오프수트.
    suited: Option<bool>,
}

/// `AA`, `AKs`, `AKo`처럼 핸드 클래스 하나를 뜻하는 표기만 읽는다.
pub(crate) fn parse_hand_class(text: &str) -> Option<HandClass> {
    let pattern = parse_class(text).ok()?;
    let suited = match pattern.suited {
        Some(suited) => suited,
        None if pattern.is_pair() => false,
        None => return None,
    };
    Some(HandClass::from_ranks(pattern.high, pattern.low, suited))
}

fn parse_class(text: &str) -> Result<ClassPattern, ExpandError<'_>> {
    if text.is_empty() {
        return Err((text, RangeErrorKind::EmptyItem));
    }
    let unknown = || (text, RangeErrorKind::UnknownNotation(text.into()));
    let mut chars = text.chars();
    let mut rank = || {
        chars
            .next()
            .and_then(|c| RANKS.iter().position(|&r| char::from(r) == c))
            .ok_or_else(unknown)
    };
    let (a, b) = (rank()?, rank()?);
    let suited = match chars.as_str() {
        "" => None,
        "s" => Some(true),
        "o" => Some(false),
        _ => return Err(unknown()),
    };
    if a == b && suited.is_some() {
        return Err((text, RangeErrorKind::SuitednessOnPair(text.into())));
    }
    Ok(ClassPattern {
        high: a.max(b),
        low: a.min(b),
        suited,
    })
}

impl ClassPattern {
    fn is_pair(self) -> bool {
        self.high == self.low
    }

    /// 두 끝을 포함한 범위. 둘 다 페어이거나, 높은 카드와 수티드 여부가 같아야 한다.
    fn through(self, other: ClassPattern) -> Option<Vec<ClassPattern>> {
        let between = |a: usize, b: usize| a.min(b)..=a.max(b);
        if self.is_pair() && other.is_pair() {
            let pair = |rank| ClassPattern {
                high: rank,
                low: rank,
                ..self
            };
            return Some(between(self.high, other.high).map(pair).collect());
        }
        let same_shape = !self.is_pair()
            && !other.is_pair()
            && self.high == other.high
            && self.suited == other.suited;
        same_shape.then(|| {
            between(self.low, other.low)
                .map(|low| ClassPattern { low, ..self })
                .collect()
        })
    }

    /// 페어는 `AA`까지, 나머지는 낮은 카드를 높은 카드 바로 아래까지 올린다.
    fn plus(self) -> Vec<ClassPattern> {
        let top = if self.is_pair() {
            RANKS.len() - 1
        } else {
            self.high - 1
        };
        let end = ClassPattern {
            high: if self.is_pair() { top } else { self.high },
            low: top,
            ..self
        };
        self.through(end).expect("같은 모양의 핸드 클래스다")
    }

    fn combos(self) -> impl Iterator<Item = Combo> {
        combos_of(self.high, self.low, self.suited)
    }
}

/// 레인지 문자열이 잘못됐을 때의 오류.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ParseRangeError {
    position: usize,
    kind: RangeErrorKind,
}

/// 레인지 문자열 오류의 원인.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum RangeErrorKind {
    /// 쉼표나 `-` 앞뒤에 적은 것이 없다.
    EmptyItem,
    UnknownNotation(String),
    /// `AAs`처럼 페어에 `s`나 `o`를 붙였다.
    SuitednessOnPair(String),
    /// `AsAs`처럼 같은 카드 두 장이다.
    SameCardCombo(String),
    /// 범위의 두 끝이 서로 다른 모양이다.
    MismatchedRange(String),
    /// 0과 1 사이의 수가 아니다.
    InvalidWeight(String),
    /// 앞 항목에 이미 있는 콤보다.
    DuplicateCombo(Combo),
}

impl ParseRangeError {
    /// `item`은 `text`의 `start`바이트에서 시작하는 항목이고, `part`는 그 안의 잘못된 조각이다.
    fn new(
        text: &str,
        start: usize,
        item: &str,
        part: &str,
        kind: RangeErrorKind,
    ) -> ParseRangeError {
        // `part`는 모두 `item`을 잘라 낸 것이라 주소 차이가 곧 항목 안의 위치다.
        let offset = (part.as_ptr() as usize)
            .checked_sub(item.as_ptr() as usize)
            .filter(|&offset| offset <= item.len())
            .unwrap_or(0);
        ParseRangeError {
            position: text[..start + offset].chars().count() + 1,
            kind,
        }
    }

    /// 잘못된 곳의 위치. 1부터 세는 글자 번호다.
    pub fn position(&self) -> usize {
        self.position
    }

    pub fn kind(&self) -> &RangeErrorKind {
        &self.kind
    }
}

impl fmt::Display for ParseRangeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "레인지 {}번째 글자: ", self.position)?;
        match &self.kind {
            RangeErrorKind::EmptyItem => f.write_str("항목이 비어 있습니다"),
            RangeErrorKind::UnknownNotation(text) => write!(f, "알 수 없는 표기입니다: {text:?}"),
            RangeErrorKind::SuitednessOnPair(text) => {
                write!(f, "페어에는 s나 o를 붙일 수 없습니다: {text:?}")
            }
            RangeErrorKind::SameCardCombo(text) => {
                write!(f, "같은 카드 두 장은 콤보가 아닙니다: {text:?}")
            }
            RangeErrorKind::MismatchedRange(text) => write!(
                f,
                "범위의 두 끝은 둘 다 페어이거나, 높은 카드와 s/o가 같아야 합니다: {text:?}"
            ),
            RangeErrorKind::InvalidWeight(text) => {
                write!(f, "가중치는 0과 1 사이의 수여야 합니다: {text:?}")
            }
            RangeErrorKind::DuplicateCombo(combo) => {
                write!(f, "콤보 {combo}가 두 번 이상 나옵니다")
            }
        }
    }
}

impl std::error::Error for ParseRangeError {}
