//! 포스트플랍 홀덤 GTO 솔버 (DCFR).
//!
//! 개발 계획은 `docs/plan.md`를 참고한다.

mod card;
mod combo;
mod evaluator;

pub use card::{Card, CardSet, ParseCardError};
pub use combo::Combo;
pub use evaluator::{HandCategory, HandRank, evaluate};
