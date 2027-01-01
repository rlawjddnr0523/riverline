//! 플랍 전의 전략 표.
//!
//! 스택마다 표가 하나다. 엔진의 `--preflop <스택> --solve-flops`가 낸 결과 파일이 있으면 그것을 쓰고, 없으면
//! 플랍 이후를 승률로 어림해 그 자리에서 푼다. 어림한 표는 최종 답과 꽤 다르다. SB의 첫 행동이 10bb에서는 31%,
//! 15bb에서는 44% 다르다(2026-12-25).

use std::collections::HashMap;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use gto_solver::{
    FlopEntry, HandClass, PreflopActions, PreflopError, PreflopFlop, PreflopGame, PreflopPlayer,
    PreflopSolution, PreflopSolveConfig, Range,
};
use serde::Deserialize;

/// 플랍의 시작 레인지에서 이보다 드물게 하는 패는 뺀다.
const RAREST_HAND: f64 = 0.001;

/// 스택 하나의 표.
pub struct Table {
    pub game: PreflopGame,
    pub origin: Origin,
    /// 순서는 `game.decisions()`와 같다.
    pub decisions: Vec<Decision>,
    /// 핸드 하나에서 플랍마다 이를 확률. 순서는 `game.flops()`와 같다.
    flop_reaches: Vec<f64>,
}

/// 표를 구한 방법.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Origin {
    /// 플랍 이후를 승률로 어림했다.
    Guessed,
    /// 대표 플랍을 풀어 구했다.
    Solved {
        /// 정한 바퀴 안에 안정됐는지. 아니면 최종 답이 아니다.
        converged: bool,
        /// 더 많은 플랍으로 확인했을 때, 완벽한 상대에게 한 판에 평균 잃는 양(bb).
        loss_bb: Option<f64>,
    },
}

/// 결정 하나의 전략. 행동의 순서는 게임의 결정과 같다.
#[derive(Clone, PartialEq, Debug)]
pub struct Decision {
    /// 핸드 하나에서 이 결정에 이를 확률.
    pub reach: f64,
    pub average_frequencies: Vec<f64>,
    /// 순서는 `HandClass::all()`과 같다.
    pub hands: Vec<Hand>,
}

#[derive(Clone, PartialEq, Debug, Deserialize)]
pub struct Hand {
    /// 이 패를 받고 이 결정에 이를 확률.
    pub reach: f64,
    pub frequencies: Vec<f64>,
    /// 핸드를 시작할 때의 칩을 0으로 둔 손익(bb). 상대가 여기까지 오는 일이 없으면 `None`이다.
    pub action_evs: Vec<Option<f64>>,
}

/// 플랍을 시작하는 곳 하나.
pub struct FlopStart<'a> {
    pub flop: &'a PreflopFlop,
    /// 핸드 하나에서 이 플랍에 이를 확률.
    pub reach: f64,
    pub sb: Range,
    pub bb: Range,
}

impl Table {
    /// 플랍 이후를 승률로 어림해 푼다. 1초쯤 걸린다.
    fn guess(stack: f64) -> Result<Table, PreflopError> {
        let game = PreflopGame::new(stack, &PreflopActions::default())?;
        let values = game.equity_flop_values(PreflopGame::DEFAULT_OOP_FACTOR)?;
        let solution = game.solve(&values, &PreflopSolveConfig::default())?;
        Ok(Table::new(game, Origin::Guessed, &solution))
    }

    fn new(game: PreflopGame, origin: Origin, solution: &PreflopSolution) -> Table {
        let values = &solution.values;
        let decisions = values
            .decisions
            .iter()
            .zip(&solution.strategy.frequencies)
            .map(|(values, frequencies)| Decision {
                reach: values.reach,
                average_frequencies: values.average_frequencies.clone(),
                hands: (0..HandClass::COUNT)
                    .map(|class| Hand {
                        reach: values.class_reach[class],
                        frequencies: frequencies.iter().map(|action| action[class]).collect(),
                        action_evs: values.action_evs.iter().map(|evs| evs[class]).collect(),
                    })
                    .collect(),
            })
            .collect();
        Table {
            game,
            origin,
            decisions,
            flop_reaches: values.flops.iter().map(|flop| flop.reach).collect(),
        }
    }

    /// 엔진이 낸 결과 파일의 내용을 읽는다.
    fn read(bytes: &[u8]) -> Result<Table, Box<dyn Error>> {
        let file: ResultFile = serde_json::from_slice(bytes)?;
        let game = PreflopGame::new(file.starting_stack, &PreflopActions::default())?;
        if !file.is_of(&game) {
            return Err("이 앱이 아는 행동과 시작 패의 결과가 아닙니다".into());
        }
        let FlopValues {
            method,
            converged,
            check,
        } = file.flop_values;
        let origin = match method.as_str() {
            "representative_flops" => Origin::Solved {
                converged,
                loss_bb: check.map(|check| check.loss_bb),
            },
            _ => Origin::Guessed,
        };
        Ok(Table {
            game,
            origin,
            decisions: file.decisions.into_iter().map(Decision::from).collect(),
            flop_reaches: file.flops.iter().map(|flop| flop.reach).collect(),
        })
    }

    /// 플랍이 깔리는 지점마다 거기에 이를 확률.
    pub fn flops(&self) -> impl Iterator<Item = (&PreflopFlop, f64)> {
        self.game
            .flops()
            .iter()
            .zip(self.flop_reaches.iter().copied())
    }

    /// `entry`로 플랍을 시작하는 곳. 이 스택의 게임에 없으면 `None`이다.
    pub fn start(&self, entry: FlopEntry) -> Option<FlopStart<'_>> {
        let (flop, reach) = self.flops().find(|(flop, _)| flop.entry == entry)?;
        let [sb, bb] = self.frequencies_to(&flop.path).map(|frequencies| {
            let items: Vec<String> = HandClass::all()
                .zip(frequencies)
                .filter(|&(_, frequency)| frequency >= RAREST_HAND)
                .map(|(class, frequency)| format!("{class}:{frequency:.4}"))
                .collect();
            // 하나도 없으면 빈 레인지다. 그런 상황은 드물어서 풀지 않는다.
            items.join(",").parse().unwrap_or_default()
        });
        Some(FlopStart {
            flop,
            reach,
            sb,
            bb,
        })
    }

    /// SB와 BB가 클래스마다 자기 행동으로 `path`까지 올 확률. `path`는 게임에 있는 길이어야 한다.
    fn frequencies_to(&self, path: &str) -> [[f64; HandClass::COUNT]; 2] {
        let mut reaches = [[1.0; HandClass::COUNT]; 2];
        let mut before = String::new();
        for step in path.split('/') {
            let (known, decision) = self
                .game
                .decisions()
                .iter()
                .zip(&self.decisions)
                .find(|(known, _)| known.path == before)
                .expect("게임에 있는 길이다");
            let action = known
                .actions
                .iter()
                .position(|action| action.to_string() == step)
                .expect("게임에 있는 길이다");
            let side = match known.player {
                PreflopPlayer::Sb => 0,
                PreflopPlayer::Bb => 1,
            };
            for (reach, hand) in reaches[side].iter_mut().zip(&decision.hands) {
                *reach *= hand.frequencies[action];
            }
            if !before.is_empty() {
                before.push('/');
            }
            before.push_str(step);
        }
        reaches
    }
}

/// 엔진의 `--preflop`이 내는 JSON에서 쓰는 부분.
#[derive(Deserialize)]
struct ResultFile {
    starting_stack: f64,
    flop_values: FlopValues,
    decisions: Vec<DecisionLine>,
    flops: Vec<FlopLine>,
}

#[derive(Deserialize)]
struct FlopValues {
    method: String,
    #[serde(default)]
    converged: bool,
    #[serde(default)]
    check: Option<Check>,
}

#[derive(Deserialize)]
struct Check {
    loss_bb: f64,
}

#[derive(Deserialize)]
struct DecisionLine {
    path: String,
    reach: f64,
    actions: Vec<String>,
    average_frequencies: Vec<f64>,
    hand_classes: Vec<HandLine>,
}

#[derive(Deserialize)]
struct HandLine {
    hand_class: String,
    #[serde(flatten)]
    hand: Hand,
}

#[derive(Deserialize)]
struct FlopLine {
    path: String,
    reach: f64,
}

impl ResultFile {
    /// `game`의 결정, 행동, 시작 패, 플랍이 빠짐없이 같은 순서로 있는지.
    fn is_of(&self, game: &PreflopGame) -> bool {
        let decisions = self.decisions.len() == game.decisions().len()
            && self
                .decisions
                .iter()
                .zip(game.decisions())
                .all(|(line, known)| {
                    let actions = known.actions.iter().map(ToString::to_string);
                    line.path == known.path
                        && line.actions.iter().cloned().eq(actions)
                        && line.is_whole()
                });
        let flops = self.flops.iter().map(|flop| &flop.path);
        decisions && flops.eq(game.flops().iter().map(|flop| &flop.path))
    }
}

impl DecisionLine {
    /// 시작 패마다 행동의 수만큼 값이 있는지.
    fn is_whole(&self) -> bool {
        let actions = self.actions.len();
        let names = self.hand_classes.iter().map(|line| line.hand_class.clone());
        self.average_frequencies.len() == actions
            && names.eq(HandClass::all().map(|class| class.to_string()))
            && self.hand_classes.iter().all(|HandLine { hand, .. }| {
                hand.frequencies.len() == actions && hand.action_evs.len() == actions
            })
    }
}

impl From<DecisionLine> for Decision {
    fn from(line: DecisionLine) -> Decision {
        Decision {
            reach: line.reach,
            average_frequencies: line.average_frequencies,
            hands: line
                .hand_classes
                .into_iter()
                .map(|line| line.hand)
                .collect(),
        }
    }
}

/// 스택마다의 표. 결과 파일이 없는 스택은 처음 물을 때 풀어 두고 다시 쓴다.
#[derive(Default)]
pub struct Tables {
    /// 열쇠는 스택의 비트다.
    known: Mutex<HashMap<u64, Arc<Table>>>,
}

impl Tables {
    /// `folder`에 있는 결과 파일(`.json`)을 모두 읽는다. 스택이 같으면 이름이 뒤인 것을 쓴다. 읽지 못한 파일마다
    /// 그 까닭도 돌려준다. 폴더가 없으면 결과가 하나도 없는 것이다.
    pub fn read(folder: &Path) -> (Tables, Vec<String>) {
        let mut known = HashMap::new();
        let mut problems = Vec::new();
        for path in json_files(folder) {
            let table = fs::read(&path)
                .map_err(Box::from)
                .and_then(|bytes| Table::read(&bytes));
            match table {
                Ok(table) => {
                    known.insert(table.game.starting_stack().to_bits(), Arc::new(table));
                }
                Err(error) => problems.push(format!("{}: {error}", path.display())),
            }
        }
        let known = Mutex::new(known);
        (Tables { known }, problems)
    }

    pub fn at(&self, stack: f64) -> Result<Arc<Table>, PreflopError> {
        let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(table) = known.get(&stack.to_bits()) {
            return Ok(Arc::clone(table));
        }
        let table = Arc::new(Table::guess(stack)?);
        known.insert(stack.to_bits(), Arc::clone(&table));
        Ok(table)
    }

    /// 대표 플랍을 풀어 구한 표가 있는지. 없으면 `at`은 어림한 표를 준다.
    pub fn is_solved(&self, stack: f64) -> bool {
        let known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        known
            .get(&stack.to_bits())
            .is_some_and(|table| table.origin != Origin::Guessed)
    }
}

/// `folder`에 있는 `.json` 파일들. 이름 순이고, 폴더가 없으면 비어 있다.
pub fn json_files(folder: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .filter_map(|file| Some(file.ok()?.path()))
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .collect();
    paths.sort();
    paths
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    /// 엔진이 결과 파일에 적는 꼴.
    fn result_file(table: &Table, flop_values: Value) -> Value {
        let decisions = table.game.decisions().iter().zip(&table.decisions);
        let decisions = decisions.map(|(known, decision)| {
            let hands = HandClass::all().zip(&decision.hands);
            let hands = hands.map(|(class, hand)| {
                json!({
                    "hand_class": class.to_string(),
                    "reach": hand.reach,
                    "frequencies": hand.frequencies,
                    "action_evs": hand.action_evs,
                })
            });
            json!({
                "path": known.path,
                "player": known.player.to_string(),
                "reach": decision.reach,
                "actions": known.actions.iter().map(ToString::to_string).collect::<Vec<_>>(),
                "average_frequencies": decision.average_frequencies,
                "hand_classes": hands.collect::<Vec<_>>(),
            })
        });
        let flops = table.flops().map(|(flop, reach)| {
            json!({
                "path": flop.path,
                "pot": flop.pot,
                "effective_stack": flop.effective_stack,
                "reach": reach,
            })
        });
        json!({
            "starting_stack": table.game.starting_stack(),
            "flop_values": flop_values,
            "exploitability": 0.0,
            "decisions": decisions.collect::<Vec<_>>(),
            "flops": flops.collect::<Vec<_>>(),
        })
    }

    fn solved(converged: bool) -> Value {
        json!({
            "method": "representative_flops",
            "converged": converged,
            "check": converged.then(|| json!({ "flops": 100, "loss_bb": 0.0079 })),
        })
    }

    /// 행동을 따라가며 곱한 확률이 엔진이 구한 플랍의 레인지와 같다.
    #[test]
    fn flop_ranges_follow_from_the_strategy() {
        let game = PreflopGame::new(25.0, &PreflopActions::default()).unwrap();
        let values = game
            .equity_flop_values(PreflopGame::DEFAULT_OOP_FACTOR)
            .unwrap();
        let config = PreflopSolveConfig::default();
        let solution = game.solve(&values, &config).unwrap();
        let table = Table::new(game, Origin::Guessed, &solution);
        assert_eq!(table.flops().count(), 4);
        for ((flop, reach), expected) in table.flops().zip(&solution.values.flops) {
            assert_eq!(reach, expected.reach);
            let [sb, bb] = table.frequencies_to(&flop.path);
            for class in 0..HandClass::COUNT {
                assert!(
                    (sb[class] - expected.sb[class]).abs() < 1e-12,
                    "{}",
                    flop.path
                );
                assert!(
                    (bb[class] - expected.bb[class]).abs() < 1e-12,
                    "{}",
                    flop.path
                );
            }
        }
        let start = table.start(FlopEntry::RaiseCall).unwrap();
        assert_eq!((start.flop.pot, start.flop.effective_stack), (4.0, 23.0));
        assert!(start.sb.iter().count() > 100);
    }

    #[test]
    fn result_files_are_used_instead_of_guessing() {
        let folder = std::env::temp_dir().join(format!("solve-app-preflop-{}", std::process::id()));
        let (empty, problems) = Tables::read(&folder);
        assert!(problems.is_empty());
        assert!(!empty.is_solved(10.0));

        fs::create_dir_all(&folder).unwrap();
        let guessed = Table::guess(10.0).unwrap();
        let write = |name: &str, file: &Value| {
            fs::write(folder.join(name), file.to_string()).unwrap();
        };
        write("10bb-1.json", &result_file(&guessed, solved(false)));
        write(
            "10bb-2.json",
            &result_file(&guessed, json!({ "method": "equity_approximation" })),
        );
        write("10bb-3.json", &result_file(&guessed, solved(true)));
        let changed = |change: fn(&mut Value)| {
            let mut file = result_file(&guessed, solved(true));
            change(&mut file);
            file
        };
        write(
            "bad-action.json",
            &changed(|file| {
                file["decisions"][0]["actions"][2] = "raise2.5bb".into();
            }),
        );
        write(
            "bad-hand.json",
            &changed(|file| {
                file["decisions"][3]["hand_classes"]
                    .as_array_mut()
                    .unwrap()
                    .swap(0, 1);
            }),
        );
        write(
            "bad-flop.json",
            &changed(|file| {
                file["flops"].as_array_mut().unwrap().pop();
            }),
        );
        fs::write(folder.join("bad-text.json"), "{").unwrap();
        fs::write(folder.join("log.txt"), "결과 파일이 아니다").unwrap();
        let (tables, problems) = Tables::read(&folder);
        fs::remove_dir_all(&folder).unwrap();

        let bad = [
            "bad-action.json",
            "bad-flop.json",
            "bad-hand.json",
            "bad-text.json",
        ];
        assert_eq!(problems.len(), bad.len(), "{problems:?}");
        for (problem, name) in problems.iter().zip(bad) {
            assert!(problem.contains(name), "{problem}");
        }
        // 이름이 가장 뒤인 파일의 것이다.
        let table = tables.at(10.0).unwrap();
        let expected = Origin::Solved {
            converged: true,
            loss_bb: Some(0.0079),
        };
        assert_eq!(table.origin, expected);
        assert_eq!(table.decisions, guessed.decisions);
        assert!(tables.is_solved(10.0));

        // 파일이 없는 스택은 어림한다.
        assert_eq!(tables.at(15.0).unwrap().origin, Origin::Guessed);
        assert!(!tables.is_solved(15.0));
        assert!(tables.at(-1.0).is_err());
    }
}
