//! 푼 판을 파일로 모아 두는 곳.
//!
//! 파일 하나가 판 하나다. 첫 줄은 목록에 보여 줄 것을 적은 JSON이고, 그다음이 엔진의 해답이다. 그래서
//! 목록은 파일마다 첫 줄만 읽어 만든다.

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use gto_solver::SavedSolution;
use serde::{Deserialize, Serialize};

use crate::api::SpotRequest;

const EXTENSION: &str = "riverline";
/// 첫 줄이 이보다 길면 우리가 쓴 파일이 아니다.
const TITLE_LIMIT: u64 = 256 << 10;

/// 파일들이 있는 폴더. 처음 저장할 때 만든다.
pub struct Library {
    folder: PathBuf,
}

/// 저장한 판의 소개.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Title {
    pub request: SpotRequest,
    pub pot: f64,
    pub stack: f64,
    /// 시작 레인지가 승률로 어림한 플랍 전 표에서 왔는지.
    pub guessed: bool,
    pub iterations: u32,
    pub exploitability: f64,
    /// 저장한 때. 1970년부터 센 초다.
    pub saved_at: u64,
}

/// 목록의 한 줄.
#[derive(Clone, PartialEq, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub id: String,
    pub bytes: u64,
    #[serde(flatten)]
    pub title: Title,
}

impl Library {
    pub fn new(folder: PathBuf) -> Library {
        Library { folder }
    }

    /// 새로 풀기 시작한 판의 이름. 저장할 때마다 같은 이름을 쓰면 앞의 것을 고쳐 쓴다.
    pub fn new_id(board: &str) -> String {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let board: String = board.chars().filter(char::is_ascii_alphanumeric).collect();
        format!("{}-{board}", now.as_millis())
    }

    /// `id`로 저장한다. 쓰다가 멈춰도 앞서 저장한 것은 그대로다.
    pub fn save(&self, id: &str, title: &Title, solution: &SavedSolution) -> io::Result<()> {
        let path = self.path(id)?;
        fs::create_dir_all(&self.folder)?;
        let unfinished = path.with_extension("tmp");
        let mut file = File::create(&unfinished)?;
        serde_json::to_writer(&mut file, title)?;
        file.write_all(b"\n")?;
        file.write_all(&solution.to_bytes())?;
        file.sync_all()?;
        fs::rename(unfinished, path)
    }

    /// 저장한 판들. 새것부터다. 읽을 수 없는 파일은 뺀다.
    pub fn list(&self) -> Vec<Entry> {
        let Ok(files) = fs::read_dir(&self.folder) else {
            return Vec::new();
        };
        let mut entries: Vec<Entry> = files
            .filter_map(|file| {
                let path = file.ok()?.path();
                let id = path.file_stem()?.to_str()?.to_string();
                (path.extension()? == EXTENSION && is_id(&id)).then_some(())?;
                Some(Entry {
                    id,
                    bytes: path.metadata().ok()?.len(),
                    title: read_title(&mut open(&path).ok()?).ok()?,
                })
            })
            .collect();
        entries.sort_by(|a, b| (b.title.saved_at, &b.id).cmp(&(a.title.saved_at, &a.id)));
        entries
    }

    pub fn open(&self, id: &str) -> io::Result<(Title, SavedSolution)> {
        let mut file = open(&self.path(id)?)?;
        let title = read_title(&mut file)?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        let solution = SavedSolution::from_bytes(&bytes).ok_or_else(broken)?;
        Ok((title, solution))
    }

    pub fn delete(&self, id: &str) -> io::Result<()> {
        fs::remove_file(self.path(id)?)
    }

    /// `id`는 화면이 보낸 것이라, 폴더 밖을 가리킬 수 있는 글자가 있으면 거절한다.
    fn path(&self, id: &str) -> io::Result<PathBuf> {
        if !is_id(id) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "저장한 판의 이름이 잘못되었습니다",
            ));
        }
        Ok(self.folder.join(id).with_extension(EXTENSION))
    }
}

fn is_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn open(path: &Path) -> io::Result<BufReader<File>> {
    Ok(BufReader::new(File::open(path)?))
}

fn read_title(file: &mut impl BufRead) -> io::Result<Title> {
    let mut line = Vec::new();
    file.take(TITLE_LIMIT).read_until(b'\n', &mut line)?;
    serde_json::from_slice(&line).map_err(|_| broken())
}

fn broken() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "저장한 판을 읽을 수 없습니다. 파일이 깨졌거나 다른 버전에서 저장했습니다",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use gto_solver::{SpotConfig, parse_cards, solve};

    fn title(saved_at: u64) -> Title {
        Title {
            request: serde_json::from_value(serde_json::json!({
                "board": "Ks7d2c5h",
                "start": {
                    "kind": "custom", "oop": "AA", "ip": "KK",
                    "pot": 10.0, "stack": 20.0, "aggressor": null,
                },
                "target": 0.01,
            }))
            .unwrap(),
            pot: 10.0,
            stack: 20.0,
            guessed: false,
            iterations: 10,
            exploitability: 0.005,
            saved_at,
        }
    }

    fn solution() -> SavedSolution {
        SavedSolution::new(
            &solve(&SpotConfig {
                board: parse_cards("Ks7d2c5h").unwrap(),
                oop_range: "TT+,AQs+".parse().unwrap(),
                ip_range: "88+,AJs+".parse().unwrap(),
                starting_pot: 10.0,
                effective_stack: 20.0,
                target_exploitability: 0.05,
                threads: 1,
                ..SpotConfig::default()
            })
            .unwrap(),
        )
    }

    /// 시험마다 다른 폴더. 끝나면 지운다.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Folder {
            let name = format!("solve-app-{name}-{}", std::process::id());
            Folder(std::env::temp_dir().join(name))
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_saved_spot_is_listed_opened_and_deleted() {
        let folder = Folder::new("round-trip");
        let library = Library::new(folder.0.clone());
        assert_eq!(library.list(), []);
        let mut solution = solution();
        library.save("1-a", &title(100), &solution).unwrap();
        library.save("2-b", &title(300), &solution).unwrap();
        library.save("3-c", &title(200), &solution).unwrap();
        // 같은 이름으로 저장하면 고쳐 쓴다.
        library.save("1-a", &title(400), &solution).unwrap();
        let ids: Vec<String> = library.list().into_iter().map(|entry| entry.id).collect();
        assert_eq!(ids, ["1-a", "2-b", "3-c"]);

        let (found, mut opened) = library.open("2-b").unwrap();
        assert_eq!(found, title(300));
        assert_eq!(opened.node_at("check"), solution.node_at("check"));

        library.delete("2-b").unwrap();
        assert_eq!(library.list().len(), 2);
        assert!(library.open("2-b").is_err());
    }

    #[test]
    fn names_and_files_that_are_not_ours_are_refused() {
        let folder = Folder::new("strangers");
        let library = Library::new(folder.0.clone());
        for id in ["", "../secret", "a/b", "a.b", "가"] {
            assert!(library.open(id).is_err(), "{id}");
            assert!(library.delete(id).is_err(), "{id}");
            assert!(library.save(id, &title(1), &solution()).is_err(), "{id}");
        }
        fs::create_dir_all(&folder.0).unwrap();
        fs::write(folder.0.join("1-a.riverline"), "아무 글").unwrap();
        fs::write(folder.0.join("note.txt"), "아무 글").unwrap();
        assert_eq!(library.list(), []);
        // 첫 줄만 맞고 해답이 잘린 파일.
        let mut cut = serde_json::to_vec(&title(1)).unwrap();
        cut.extend(b"\nriverline");
        fs::write(folder.0.join("2-b.riverline"), cut).unwrap();
        assert_eq!(library.list().len(), 1);
        assert!(library.open("2-b").is_err());
        assert!(Library::new_id("Ks7d 2c/..").ends_with("-Ks7d2c"));
    }
}
