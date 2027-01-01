//! `ante_chart`로 만든 여러 스택의 표를, 앱의 계산기가 읽는 파일 하나로 묶는다.
//!
//! `cargo run --release --example all_in_gains -- <새 파일> <표>...`
//!
//! 표는 사람 수와 앤티가 모두 같아야 한다. 결정마다, 패마다 올인이나 콜이 폴드보다 얼마나 나은지만 남긴다(0.01bb 단위).

use std::error::Error;
use std::fs;

use serde_json::{Value, json};

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [to, files @ ..] = &args[..] else {
        return Err("사용법: all_in_gains <새 파일> <표>...".into());
    };
    let mut charts = Vec::new();
    for file in files {
        let chart: Value = serde_json::from_slice(&fs::read(file)?)?;
        if chart["converged"] != true {
            return Err(format!("{file}: 끝까지 풀리지 않은 표입니다").into());
        }
        let stack = chart["stack"].as_f64().ok_or("스택이 없습니다")?;
        charts.push((stack, chart));
    }
    charts.sort_by(|(a, _), (b, _)| a.total_cmp(b));
    let (_, first) = charts.first().ok_or("표가 없습니다")?;
    let decisions = first["decisions"].as_object().ok_or("결정이 없습니다")?;
    let paths: Vec<&String> = decisions.keys().collect();
    let mut gains = Vec::new();
    for (stack, chart) in &charts {
        let same = ["players", "ante", "hands"]
            .iter()
            .all(|name| chart[name] == first[name]);
        if !same || chart["decisions"].as_object().map(|all| all.len()) != Some(paths.len()) {
            return Err(format!("{stack}bb 표는 첫 표와 다른 게임입니다").into());
        }
        let rows = paths
            .iter()
            .map(|&path| gains_of(&chart["decisions"][path]));
        gains.push(rows.collect::<Option<Vec<_>>>().ok_or("손익이 없습니다")?);
    }
    let whole = json!({
        "players": first["players"],
        "ante": first["ante"],
        "hands": first["hands"],
        "stacks": charts.iter().map(|(stack, _)| stack).collect::<Vec<_>>(),
        "paths": paths,
        "gains": gains,
    });
    fs::write(to, whole.to_string())?;
    Ok(())
}

/// 패마다, 둘째 행동(올인이나 콜)의 손익에서 폴드의 손익을 뺀 값(0.01bb 단위).
fn gains_of(decision: &Value) -> Option<Vec<i64>> {
    let [fold, enter] = &decision["evs"].as_array()?[..] else {
        return None;
    };
    let pairs = fold.as_array()?.iter().zip(enter.as_array()?);
    pairs
        .map(|(fold, enter)| Some((100.0 * (enter.as_f64()? - fold.as_f64()?)).round() as i64))
        .collect()
}
