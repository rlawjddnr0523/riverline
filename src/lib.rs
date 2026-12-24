//! 포스트플랍 홀덤 GTO 솔버 (DCFR).
//!
//! 개발 계획은 `docs/plan.md`를 참고한다.

mod all_in;
mod board;
mod card;
mod combo;
mod dcfr;
mod evaluator;
mod exploitability;
mod hand_class;
mod memory;
mod node_path;
mod preflop;
mod push_fold;
mod range;
mod solution;
mod spot;
mod symmetry;
mod tree;
mod values;

pub use all_in::{AllInMatchup, all_in_matchup, compute_all_in_table};
pub use card::{Card, CardSet, ParseCardError, parse_cards};
pub use combo::Combo;
pub use evaluator::{HandCategory, HandRank, evaluate};
pub use hand_class::{HandClass, ParseHandClassError};
pub use node_path::check_node_path;
pub use preflop::{
    DecisionValues, FlopEntry, FlopReach, FlopValueTable, FlopValues, PreflopAction,
    PreflopActions, PreflopDecision, PreflopError, PreflopFlop, PreflopGame, PreflopPlayer,
    PreflopSolution, PreflopSolveConfig, PreflopStrategy, PreflopValues, RaiseResponse,
};
pub use push_fold::{
    PushFoldConfig, PushFoldError, PushFoldSolution, PushFoldStrategy, PushFoldValues,
    evaluate_push_fold, solve_push_fold,
};
pub use range::{ParseRangeError, Range, RangeErrorKind};
pub use solution::{
    ComboStrategy, FirstChoice, NodeStrategy, PathError, Progress, Solution, TreeEstimate,
    estimate, solve, solve_observed, solve_with_progress,
};
pub use spot::{Player, SpotConfig, SpotError};
pub use tree::{Action, BetSize, BetTree};
