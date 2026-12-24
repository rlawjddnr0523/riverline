//! 대표 플랍 목록.
//!
//! 플랍 이후의 가치를 구할 때 1,755가지를 모두 푸는 대신 쓰는 30개와 100개다([ADR 0004]).
//! 고른 플랍의 가중 평균 승률이 전체의 평균과 가깝도록 [`select_flops`](crate::select_flops)로
//! 찾았다. 모노톤, 투톤, 레인보우의 비율과 보드에 페어가 있는 비율은 가중치로 쳐서 전체와 같다.
//! 트립스의 비율은 따로 맞추지 않았다.
//!
//! 가중치는 플랍이 전체에서 차지하는 몫이고 합이 1이다. 클래스 `a` 대 `b`의 값을 모을 때는 그
//! 플랍에서 남는 콤보 쌍의 수까지 곱해 평균한다: `Σ 가중치·콤보 쌍 수·값 / Σ 가중치·콤보 쌍 수`.
//! 목록은 이 식의 승률을 기준으로 골랐다. 카드의 수트는 수트만 다른 플랍 중 하나를 대표로 적은
//! 것이라, 값을 핸드 클래스 단위로 모아 써야 한다.
//!
//! 목록은 `data/representative_flops_30.txt`와 `data/representative_flops_100.txt`에 담겨 실행
//! 파일에 함께 들어간다. 다시 만들려면 `cargo run --release --example representative_flops`.
//! 파일은 `#`으로 시작하는 설명 줄을 빼면 줄마다 `AcKd7h 0.0312` 꼴의 플랍과 가중치다.
//!
//! [ADR 0004]: ../docs/adr/0004-postflop-value-for-preflop.md

use std::sync::LazyLock;

use crate::card::{Card, parse_cards};

/// 대표 플랍 하나.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct RepresentativeFlop {
    /// 플랍 카드 3장. 랭크가 높은 것부터다.
    pub cards: [Card; 3],
    /// 0보다 크고, 한 목록에서의 합이 1이다.
    pub weight: f64,
}

/// 저장된 대표 플랍 목록.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FlopList {
    /// 평소에 쓰는 30개.
    Thirty,
    /// 30개로 충분한지 확인하는 100개.
    Hundred,
}

static THIRTY: LazyLock<Vec<RepresentativeFlop>> =
    LazyLock::new(|| parse(include_str!("../data/representative_flops_30.txt")));
static HUNDRED: LazyLock<Vec<RepresentativeFlop>> =
    LazyLock::new(|| parse(include_str!("../data/representative_flops_100.txt")));

/// 저장된 목록을 읽는다.
pub fn representative_flops(list: FlopList) -> &'static [RepresentativeFlop] {
    match list {
        FlopList::Thirty => &THIRTY,
        FlopList::Hundred => &HUNDRED,
    }
}

fn parse(text: &str) -> Vec<RepresentativeFlop> {
    text.lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let (cards, weight) = line.split_once(' ').expect("플랍과 가중치가 있다");
            let cards = parse_cards(cards).expect("카드 표기가 맞다");
            RepresentativeFlop {
                cards: cards.try_into().expect("플랍은 3장이다"),
                weight: weight.parse().expect("가중치는 수다"),
            }
        })
        .collect()
}
