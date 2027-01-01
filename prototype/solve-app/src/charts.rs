//! 여러 명이 앉은 테이블의 플랍 전 표.
//!
//! 엔진의 `table_judge … chart`와 `ante_chart`가 만든 파일을 그대로 화면에 건넨다. 두 명의 표([`crate::preflop`])와 달리 여기서
//! 새로 만들지는 못한다. `all_in_gains`가 만든, 스택마다의 올인 손익도 계산기에 건넨다.

use std::error::Error;
use std::fs;
use std::path::Path;

use serde_json::{Value, json};

use crate::preflop::json_files;

/// 파일 하나로 묶은 화면에서 뺄 드문 상황. 문제로 내지 않는 것들이다.
const RARE_REACH: f64 = 1e-3;
const HANDS: usize = 169;

/// 스택마다의 올인 손익을 두는, 표 폴더 안의 폴더.
const GAINS: &str = "all-in";

#[derive(Default)]
pub struct Charts {
    /// 사람이 적은 것부터, 사람이 같으면 앤티와 스택이 작은 것부터.
    charts: Vec<Value>,
    /// 앤티마다 하나씩, 앤티가 작은 것부터.
    gains: Vec<Value>,
}

/// `folder`에 있는 JSON 파일 가운데 `key`를 읽을 수 있고 `check`를 지난 것을 모두 읽는다. `key`가 같으면 이름이 뒤인 것을
/// 쓴다. 읽지 못한 파일마다 그 까닭을 `problems`에 적는다.
fn read_all<K: PartialOrd>(
    folder: &Path,
    key: fn(&Value) -> Option<K>,
    check: fn(&Value) -> Result<(), Box<dyn Error>>,
    problems: &mut Vec<String>,
) -> Vec<Value> {
    let mut found: Vec<Value> = Vec::new();
    for path in json_files(folder) {
        let value = fs::read(&path).map_err(Box::from).and_then(|bytes| {
            let value: Value = serde_json::from_slice(&bytes)?;
            check(&value)?;
            Ok::<_, Box<dyn Error>>(value)
        });
        match value {
            Ok(value) => {
                found.retain(|other| key(other) != key(&value));
                found.push(value);
            }
            Err(error) => problems.push(format!("{}: {error}", path.display())),
        }
    }
    found.sort_by(|a, b| key(a).partial_cmp(&key(b)).expect("읽을 때 확인했다"));
    found
}

/// 계산기가 쓸 수 있는 손익인지 본다. 스택은 작은 것부터이고, 스택마다, 경로마다, 시작 패마다 수가 하나씩 있어야 한다.
fn check_gains(gains: &Value) -> Result<(), Box<dyn Error>> {
    let list = |name: &str| gains[name].as_array().filter(|list| !list.is_empty());
    ante(gains).ok_or("앤티가 수가 아닙니다")?;
    gains["players"].as_u64().ok_or("사람 수가 없습니다")?;
    let stacks = list("stacks").ok_or("스택이 없습니다")?;
    if !stacks.is_sorted_by(|a, b| a.as_f64().is_some() && a.as_f64() < b.as_f64()) {
        return Err("스택이 작은 것부터 적혀 있지 않습니다".into());
    }
    let paths = list("paths").ok_or("상황이 없습니다")?;
    let is_row = |row: &Value| {
        let row = row.as_array();
        row.is_some_and(|row| row.len() == HANDS && row.iter().all(Value::is_number))
    };
    let is_whole = |rows: &Value| {
        let rows = rows.as_array();
        rows.is_some_and(|rows| rows.len() == paths.len() && rows.iter().all(is_row))
    };
    let tables = list("gains").ok_or("손익이 없습니다")?;
    let hands = list("hands").map(Vec::len);
    if hands != Some(HANDS) || tables.len() != stacks.len() || !tables.iter().all(is_whole) {
        return Err("손익의 수가 모자랍니다".into());
    }
    Ok(())
}

/// BB가 내는 앤티(bb). 적혀 있지 않으면 없는 것이다.
fn ante(chart: &Value) -> Option<f64> {
    chart.get("ante").map_or(Some(0.0), Value::as_f64)
}

/// 표 하나를 가리키는 사람 수, 앤티, 스택(bb).
fn key(chart: &Value) -> Option<(u64, f64, f64)> {
    let players = chart["players"].as_u64()?;
    Some((players, ante(chart)?, chart["stack"].as_f64()?))
}

/// 화면이 그릴 수 있는 표인지 본다.
fn check(chart: &Value) -> Result<(), Box<dyn Error>> {
    let size = |value: &Value| value.as_array().map(Vec::len);
    key(chart).ok_or("사람 수나 스택이 없거나 앤티가 수가 아닙니다")?;
    if size(&chart["hands"]) != Some(HANDS) {
        return Err("시작 패가 169가지가 아닙니다".into());
    }
    let decisions = chart["decisions"].as_object().ok_or("결정이 없습니다")?;
    if !decisions.contains_key("") {
        return Err("첫 결정이 없습니다".into());
    }
    for (path, decision) in decisions {
        let actions = size(&decision["actions"]).filter(|&count| count > 0);
        let is_row = |row: &Value| size(row) == Some(HANDS);
        let has_rows = |name: &str, or_null: bool| {
            let rows = decision[name].as_array();
            rows.is_some_and(|rows| {
                Some(rows.len()) == actions
                    && rows
                        .iter()
                        .all(|row| is_row(row) || (or_null && row.is_null()))
            })
        };
        let whole = decision["seat"].is_string()
            && decision["reach"].is_number()
            && size(&decision["averages"]) == actions
            && is_row(&decision["shares"])
            && has_rows("frequencies", false)
            && has_rows("evs", true);
        if !whole {
            return Err(format!("결정 '{path}'의 값이 모자랍니다").into());
        }
    }
    Ok(())
}

impl Charts {
    /// `folder`에 있는 표(`.json`)와 그 안의 `all-in` 폴더에 있는 손익을 모두 읽는다. 사람 수, 앤티, 스택이 같으면 이름이
    /// 뒤인 것을 쓴다. 읽지 못한 파일마다 그 까닭도 돌려준다.
    pub fn read(folder: &Path) -> (Charts, Vec<String>) {
        let mut problems = Vec::new();
        let charts = read_all(folder, key, check, &mut problems);
        let gains = read_all(&folder.join(GAINS), ante, check_gains, &mut problems);
        (Charts { charts, gains }, problems)
    }

    /// 표마다의 사람 수, 스택, 앤티.
    pub fn list(&self) -> Value {
        let charts = self.charts.iter();
        charts
            .map(|chart| json!({ "players": chart["players"], "stack": chart["stack"], "ante": ante(chart) }))
            .collect()
    }

    pub fn at(&self, players: u64, stack: f64, ante: f64) -> Option<&Value> {
        let mut charts = self.charts.iter();
        charts.find(|chart| key(chart) == Some((players, ante, stack)))
    }

    /// 앤티가 `wanted`일 때 스택마다의 올인 손익.
    pub fn gains(&self, wanted: f64) -> Option<&Value> {
        self.gains.iter().find(|gains| ante(gains) == Some(wanted))
    }

    /// 서버 없이 열 수 있게, 표와 화면을 묶은 HTML 파일 하나.
    pub fn page(&self) -> String {
        let mut charts = self.charts.clone();
        for chart in &mut charts {
            if let Some(decisions) = chart["decisions"].as_object_mut() {
                decisions.retain(|_, decision| decision["reach"].as_f64() >= Some(RARE_REACH));
            }
        }
        let script = |text: &str| format!("<script>\n{text}</script>");
        let parts = [
            (
                r#"<link rel="stylesheet" href="style.css">"#,
                format!("<style>\n{}</style>", include_str!("../web/style.css")),
            ),
            (
                r#"<script src="common.js"></script>"#,
                script(&format!(
                    "window.packedCharts = {};\nwindow.packedGains = {};\n",
                    json!(charts),
                    json!(self.gains)
                )) + &script(include_str!("../web/common.js")),
            ),
            (
                r#"<script src="seats.js"></script>"#,
                script(include_str!("../web/seats.js")),
            ),
            (
                r#"<script src="calc.js"></script>"#,
                script(include_str!("../web/calc.js")),
            ),
            (
                r#"<script src="table.js"></script>"#,
                script(include_str!("../web/table.js")),
            ),
        ];
        let page = include_str!("../web/table.html").to_owned();
        parts.iter().fold(page, |page, (link, inside)| {
            assert!(page.contains(link), "화면에 {link}이(가) 있다");
            page.replacen(link, inside, 1)
        })
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// 결정이 둘뿐인 표. 뒤의 것은 드물다.
    pub fn chart(players: u64, stack: f64) -> Value {
        let row = vec![0.5; HANDS];
        let decision = |reach: f64| {
            json!({
                "seat": "utg", "reach": reach, "actions": ["fold", "allin"], "averages": [0.5, 0.5],
                "shares": row, "frequencies": [row, row], "evs": [row, null],
            })
        };
        json!({
            "players": players, "stack": stack, "converged": true, "gain": 0.003,
            "hands": vec!["AA"; HANDS], "decisions": { "": decision(1.0), "allin": decision(1e-4) },
        })
    }

    /// 상황이 하나뿐인 손익.
    pub fn gains(ante: f64) -> Value {
        json!({
            "players": 9, "ante": ante, "hands": vec!["AA"; HANDS], "stacks": [2.0, 3.0], "paths": [""],
            "gains": [[vec![5; HANDS]], [vec![-5; HANDS]]],
        })
    }

    #[test]
    fn gains_are_read_by_ante() {
        let folder = std::env::temp_dir().join(format!("solve-app-gains-{}", std::process::id()));
        let inside = folder.join(GAINS);
        fs::create_dir_all(&inside).unwrap();
        let (mut unsorted, mut short, mut narrow) = (gains(2.0), gains(2.0), gains(2.0));
        unsorted["stacks"] = json!([3.0, 2.0]);
        short["gains"] = json!([[vec![5; HANDS]]]);
        narrow["gains"][1][0] = json!([5]);
        for (name, value) in [
            ("0.json", gains(0.0)),
            ("1.json", gains(1.0)),
            ("2.json", unsorted),
            ("3.json", short),
            ("4.json", narrow),
        ] {
            fs::write(inside.join(name), value.to_string()).unwrap();
        }
        let (charts, problems) = Charts::read(&folder);
        fs::remove_dir_all(&folder).unwrap();
        assert_eq!(problems.len(), 3, "{problems:?}");
        assert_eq!(charts.gains(0.0), Some(&gains(0.0)));
        assert_eq!(charts.gains(1.0), Some(&gains(1.0)));
        assert_eq!(charts.gains(2.0), None);
        assert_eq!(charts.list(), json!([]));
        assert!(charts.page().contains("window.packedGains = [{"));
    }

    #[test]
    fn charts_are_read_listed_and_packed() {
        let folder = std::env::temp_dir().join(format!("solve-app-charts-{}", std::process::id()));
        assert_eq!(Charts::read(&folder).0.list(), json!([]));
        fs::create_dir_all(&folder).unwrap();
        let mut broken = chart(9, 20.0);
        broken["decisions"][""]["evs"] = json!([null]);
        let mut newer = chart(9, 10.0);
        newer["gain"] = json!(0.001);
        let mut with_ante = chart(9, 5.0);
        with_ante["ante"] = json!(1.0);
        for (name, value) in [
            ("a.json", chart(9, 15.0)),
            ("b.json", chart(9, 10.0)),
            ("c.json", newer.clone()),
            ("d.json", broken),
            ("e.json", json!({ "players": 9 })),
            ("f.json", with_ante.clone()),
        ] {
            fs::write(folder.join(name), value.to_string()).unwrap();
        }
        let (charts, problems) = Charts::read(&folder);
        fs::remove_dir_all(&folder).unwrap();
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(problems[0].contains("d.json") && problems[1].contains("e.json"));
        let listed = json!([
            { "players": 9, "stack": 10.0, "ante": 0.0 },
            { "players": 9, "stack": 15.0, "ante": 0.0 },
            { "players": 9, "stack": 5.0, "ante": 1.0 },
        ]);
        assert_eq!(charts.list(), listed);
        assert_eq!(charts.at(9, 10.0, 0.0), Some(&newer));
        assert_eq!(charts.at(9, 5.0, 1.0), Some(&with_ante));
        assert_eq!(charts.at(9, 5.0, 0.0), None);
        assert_eq!(charts.at(6, 10.0, 0.0), None);

        // 묶은 파일은 다른 파일을 부르지 않고, 드문 상황은 뺀다.
        let page = charts.page();
        assert!(!page.contains("src=") && !page.contains("<link"));
        assert!(page.contains("window.packedCharts = [{"));
        assert!(!page.contains(r#""allin":{"#));
        assert_eq!(page.matches("</script>").count(), 5);
    }
}
