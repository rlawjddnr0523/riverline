//! JSON 설정 파일의 스팟을 풀어 결과를 JSON으로 출력하는 CLI.
//!
//! 여기서는 JSON 변환만 하고, 로직은 모두 라이브러리에 둔다.

use std::error::Error;
use std::ffi::OsString;
use std::io::Write;
use std::path::Path;
use std::process::ExitCode;

use gto_solver::{
    BetSize, BetTree, Player, Solution, SpotConfig, parse_cards, solve_with_progress,
};
use serde::{Deserialize, Serialize};

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let [path] = args.as_slice() else {
        eprintln!("사용법: gto-solver <설정 파일.json>");
        return ExitCode::from(2);
    };
    match run(Path::new(path)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("오류: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(path: &Path) -> Result<(), Box<dyn Error>> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("설정 파일 {}을(를) 읽지 못했습니다: {e}", path.display()))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let config: ConfigJson = serde_json::from_str(text)
        .map_err(|e| format!("설정 파일의 JSON 내용이 잘못됐습니다: {e}"))?;
    let solution = solve_with_progress(&config.into_spot()?, |iterations, exploitability| {
        // 진행 상황은 참고용이라 표준 오류가 닫혀 있어도 풀이를 계속한다.
        let _ = writeln!(
            std::io::stderr(),
            "반복 {iterations}: exploitability {:.4}% (시작 팟 대비)",
            exploitability * 100.0
        );
    })?;

    let mut stdout = std::io::stdout().lock();
    serde_json::to_writer(&mut stdout, &OutputJson::from(&solution))?;
    writeln!(stdout)?;
    Ok(())
}

/// 설정 파일. 생략한 항목은 라이브러리의 기본값을 쓴다.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfigJson {
    board: String,
    oop_range: String,
    ip_range: String,
    starting_pot: f64,
    effective_stack: f64,
    /// `"oop"` 또는 `"ip"`.
    previous_aggressor: Option<PlayerJson>,
    #[serde(default)]
    bet_tree: BetTreeJson,
    target_exploitability: Option<f64>,
    max_iterations: Option<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum PlayerJson {
    Oop,
    Ip,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct BetTreeJson {
    flop: Option<Vec<BetSizeJson>>,
    turn: Option<Vec<BetSizeJson>>,
    river: Option<Vec<BetSizeJson>>,
    raise_sizes: Option<Vec<f64>>,
    raise_cap: Option<u32>,
    donk_bet: Option<bool>,
    all_in_threshold: Option<f64>,
}

/// 팟 대비 비율(숫자) 또는 `"allin"`.
#[derive(Deserialize)]
#[serde(
    untagged,
    expecting = "벳 크기는 팟 대비 비율(숫자)이나 \"allin\"이어야 합니다"
)]
enum BetSizeJson {
    Pot(f64),
    AllIn(AllInJson),
}

#[derive(Deserialize)]
enum AllInJson {
    #[serde(rename = "allin")]
    AllIn,
}

impl ConfigJson {
    fn into_spot(self) -> Result<SpotConfig, String> {
        let defaults = SpotConfig::default();
        Ok(SpotConfig {
            board: parse_cards(&self.board).map_err(|e| format!("board: {e}"))?,
            oop_range: self
                .oop_range
                .parse()
                .map_err(|e| format!("oop_range: {e}"))?,
            ip_range: self
                .ip_range
                .parse()
                .map_err(|e| format!("ip_range: {e}"))?,
            starting_pot: self.starting_pot,
            effective_stack: self.effective_stack,
            previous_aggressor: self.previous_aggressor.map(|player| match player {
                PlayerJson::Oop => Player::Oop,
                PlayerJson::Ip => Player::Ip,
            }),
            bet_tree: self.bet_tree.into_bet_tree(),
            target_exploitability: self
                .target_exploitability
                .unwrap_or(defaults.target_exploitability),
            max_iterations: self.max_iterations.unwrap_or(defaults.max_iterations),
        })
    }
}

impl BetTreeJson {
    fn into_bet_tree(self) -> BetTree {
        let defaults = BetTree::default();
        let sizes = |given: Option<Vec<BetSizeJson>>, default: Vec<BetSize>| match given {
            Some(sizes) => sizes
                .into_iter()
                .map(|size| match size {
                    BetSizeJson::Pot(fraction) => BetSize::Pot(fraction),
                    BetSizeJson::AllIn(_) => BetSize::AllIn,
                })
                .collect(),
            None => default,
        };
        BetTree {
            flop: sizes(self.flop, defaults.flop),
            turn: sizes(self.turn, defaults.turn),
            river: sizes(self.river, defaults.river),
            raise_sizes: self.raise_sizes.unwrap_or(defaults.raise_sizes),
            raise_cap: self.raise_cap.unwrap_or(defaults.raise_cap),
            donk_bet: self.donk_bet.unwrap_or(defaults.donk_bet),
            all_in_threshold: self.all_in_threshold.unwrap_or(defaults.all_in_threshold),
        }
    }
}

#[derive(Serialize)]
struct OutputJson {
    exploitability: f64,
    iterations: u32,
    root: NodeJson,
}

#[derive(Serialize)]
struct NodeJson {
    player: String,
    actions: Vec<String>,
    combos: Vec<ComboJson>,
}

#[derive(Serialize)]
struct ComboJson {
    combo: String,
    weight: f32,
    /// `actions`와 같은 순서다.
    frequencies: Vec<f32>,
}

impl From<&Solution> for OutputJson {
    fn from(solution: &Solution) -> OutputJson {
        let root = solution.root();
        OutputJson {
            exploitability: solution.exploitability(),
            iterations: solution.iterations(),
            root: NodeJson {
                player: root.player.to_string(),
                actions: root.actions.iter().map(ToString::to_string).collect(),
                combos: root
                    .combos
                    .into_iter()
                    .map(|combo| ComboJson {
                        combo: combo.combo.to_string(),
                        weight: combo.weight,
                        frequencies: combo.frequencies,
                    })
                    .collect(),
            },
        }
    }
}
