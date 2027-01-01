//! 포스트플랍 홀덤 GTO 솔버 (DCFR).
//!
//! 개발 계획은 `docs/plan.md`를 참고한다.

mod all_in;
mod board;
mod card;
mod class_values;
mod combo;
mod dcfr;
mod evaluator;
mod exploitability;
mod flop_equity;
mod flop_search;
mod flop_store;
mod flop_values;
#[cfg(all(any(windows, target_os = "macos"), feature = "gpu"))]
pub mod gpu;
mod hand_class;
mod iteration;
mod memory;
mod node_path;
mod preflop;
mod push_fold;
mod range;
mod representative_flops;
mod routes;
mod solution;
mod spot;
mod symmetry;
mod table_game;
mod table_iteration;
mod tables;
mod three_way;
mod tree;
mod values;

pub use all_in::{AllInMatchup, all_in_matchup, compute_all_in_table};
pub use card::{Card, CardSet, ParseCardError, parse_cards};
pub use class_values::{ClassPairValue, ClassValues};
pub use combo::Combo;
pub use evaluator::{HandCategory, HandRank, evaluate};
pub use flop_equity::{FlopEquities, FlopMatchup, canonical_flops};
pub use flop_search::{
    FlopError, FlopSearch, SelectedFlop, flop_error, optimize_flop_weights, select_flops,
};
pub use flop_store::{FlopResult, FlopStoreError};
pub use flop_values::{
    DEFAULT_MIN_WEIGHT, FLOP_VALUE_MEMORY_LIMIT, FlopValueError, flop_value_spot, table_flop_spot,
};
pub use hand_class::{HandClass, ParseHandClassError};
#[cfg(all(any(windows, target_os = "macos"), feature = "gpu"))]
pub use iteration::solve_flop_on_gpu;
pub use iteration::{
    CheckReport, FlopBatch, FlopBatchReport, FlopSolver, IterationConfig, IterationError,
    IterationEvent, IterationReport, IterationWork, MissedFlop, RareFlop, RoundReport,
    average_ev_change, iterate, iteration_work, solve_flop,
};
pub use memory::peak_memory_bytes;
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
pub use representative_flops::{FlopList, RepresentativeFlop, representative_flops};
pub use solution::{
    ComboStrategy, FirstChoice, NodeStrategy, PathError, Progress, RootEv, Solution, TreeEstimate,
    estimate, solve, solve_observed, solve_with_progress,
};
pub use spot::{Player, SpotConfig, SpotError};
pub use table_game::{
    Estimate, Leak, RivalOverlap, Seat, SeatTrial, TableDecision, TableEnd, TableFlop,
    TableFlopReach, TableGame, TableModel, TableSolution, TableSolveConfig, TableStart,
    TableTrialConfig, TableValues, ThreeWayFavorite,
};
pub use table_iteration::{
    TableCheckReport, TableIterationConfig, TableIterationEvent, TableIterationReport,
    TableRoundReport, iterate_table,
};
pub use three_way::{ThreeWayEquities, ThreeWayMatchup};
pub use tree::{Action, BetSize, BetTree};
