pub mod backend;
pub mod malody_counter;
pub mod report;

use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Result, bail, ensure};

pub const DELTA_BINS: usize = 10;
pub const DELTA_BIN_LABELS: [&str; DELTA_BINS] =
    ["0", "0.5", "1", "1.5", "2", "2.5", "3", "3.5", "4", "4.5"];
pub const PLUS_2_5_BIN_START: usize = 5;
pub const PLUS_2_5_THRESHOLD: usize = 10;

#[derive(Clone, Debug, Default)]
pub struct Play {
    pub hash: String,
    pub chart_ext: String, // ".osu" or ".mc"
    pub source: String,    // "osu" or "malody"
    pub artist: String,
    pub title: String,
    pub creator: String,
    pub version: String,
    pub player: String,
    pub time: String,
    pub mods: u32,
    pub notes: u32,
    pub lns: u32,
    pub judgments: [u32; 6], // MAX, 300, 200, 100, 50, MISS
    pub acc: f64,
    pub rating_acc: f64,
    pub level: f64,
    pub rating: f64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LevelDeltaRow {
    pub level_floor: i64,
    pub total_count: usize,
    pub delta_counts: [usize; DELTA_BINS],
    pub plus_2_5_count: usize,
}

#[derive(Clone, Debug)]
pub struct AnalyzeResult {
    pub osu_play_count: usize,
    pub malody_play_count: usize,
    pub merged_filtered_maps: usize,
    pub rows: Vec<LevelDeltaRow>,
    pub highest_level_plus_2_5_ge_10: i64,
}

/// Validate an osu! stable directory using the same criteria as mania-rating-gui:
/// both `osu!.db` and `scores.db` must exist in the selected folder.
pub fn validate_osu_dir(dir: &Path) -> Result<()> {
    ensure!(dir.is_dir(), "osu! 目录不存在：{}", dir.display());
    ensure!(
        dir.join("osu!.db").is_file() && dir.join("scores.db").is_file(),
        "该路径下缺少 osu!.db 或 scores.db 文件：{}",
        dir.display()
    );
    Ok(())
}

/// Validate a Malody V directory: both `replay` and `chart` subdirectories must exist.
pub fn validate_malody_dir(dir: &Path) -> Result<()> {
    ensure!(dir.is_dir(), "Malody V 目录不存在：{}", dir.display());
    ensure!(
        dir.join("replay").is_dir() && dir.join("chart").is_dir(),
        "该路径下缺少 replay 或 chart 文件夹：{}",
        dir.display()
    );
    Ok(())
}

#[cfg(windows)]
pub fn detect_osu_dir() -> Option<PathBuf> {
    use winreg::{
        RegKey,
        enums::{HKEY_CLASSES_ROOT, HKEY_CURRENT_USER},
    };
    [
        (HKEY_CLASSES_ROOT, r"osustable.File.osz\Shell\Open\Command"),
        (
            HKEY_CURRENT_USER,
            r"Software\Classes\osustable.File.osz\Shell\Open\Command",
        ),
    ]
    .into_iter()
    .find_map(|(root, key)| {
        let command: String = RegKey::predef(root)
            .open_subkey(key)
            .ok()?
            .get_value("")
            .ok()?;
        let command = command.trim_start();
        let exe = if let Some(quoted) = command.strip_prefix('"') {
            quoted.split_once('"')?.0
        } else {
            command.split_whitespace().next()?
        };
        let dir = Path::new(exe).parent()?;
        validate_osu_dir(dir).ok().map(|()| dir.to_path_buf())
    })
}

#[cfg(not(windows))]
pub fn detect_osu_dir() -> Option<PathBuf> {
    None
}

fn parse_vdf_value(line: &str, key: &str) -> Option<String> {
    let mut iter = line.split('"');
    let _before = iter.next()?;
    let k = iter.next()?;
    if !k.eq_ignore_ascii_case(key) {
        return None;
    }
    let _between = iter.next()?;
    let v = iter.next()?;
    Some(v.replace("\\\\", "\\"))
}

fn detect_malody_from_steam(steam_path: &Path) -> Option<PathBuf> {
    let vdf_path = steam_path.join("steamapps").join("libraryfolders.vdf");
    let mut libraries = vec![steam_path.to_path_buf()];
    if let Ok(text) = fs::read_to_string(&vdf_path) {
        for line in text.lines() {
            if let Some(path) = parse_vdf_value(line, "path") {
                let p = PathBuf::from(path);
                if !libraries.contains(&p) {
                    libraries.push(p);
                }
            }
        }
    }
    for lib in libraries {
        let manifest = lib.join("steamapps").join("appmanifest_1512940.acf");
        if let Ok(text) = fs::read_to_string(&manifest) {
            for line in text.lines() {
                if let Some(installdir) = parse_vdf_value(line, "installdir") {
                    let dir = lib.join("steamapps").join("common").join(installdir);
                    if validate_malody_dir(&dir).is_ok() {
                        return Some(dir);
                    }
                }
            }
        }
    }
    None
}

#[cfg(windows)]
pub fn detect_malody_dir() -> Option<PathBuf> {
    use winreg::{
        RegKey,
        enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE},
    };
    for key in [
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Steam App 1512940",
        r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\Steam App 1512940",
    ] {
        if let Ok(subkey) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(key) {
            if let Ok(loc) = subkey.get_value::<String, _>("InstallLocation") {
                let dir = PathBuf::from(loc.trim());
                if validate_malody_dir(&dir).is_ok() {
                    return Some(dir);
                }
            }
        }
    }
    let steam_path = [
        (HKEY_CURRENT_USER, r"Software\Valve\Steam", "SteamPath"),
        (
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\WOW6432Node\Valve\Steam",
            "InstallPath",
        ),
        (HKEY_LOCAL_MACHINE, r"SOFTWARE\Valve\Steam", "InstallPath"),
    ]
    .into_iter()
    .find_map(|(root, key, val)| {
        RegKey::predef(root)
            .open_subkey(key)
            .ok()?
            .get_value::<String, _>(val)
            .ok()
            .map(PathBuf::from)
    })?;
    detect_malody_from_steam(&steam_path)
}

#[cfg(not(windows))]
pub fn detect_malody_dir() -> Option<PathBuf> {
    None
}

/// Apply the standard filter rules (`rating_acc >= 96.0` and `lns / total <= 25%`),
/// deduplicate by `(hash, chart_ext)` picking the highest rating, and aggregate
/// delta bin counts per `floor(level)`.
pub fn summarize_filtered_deltas(plays: &[Play]) -> (usize, Vec<LevelDeltaRow>, i64) {
    let rows = report::filtered_level_delta_rows(plays);
    let merged_filtered_maps: usize = rows.iter().map(|r| r.total_count).sum();
    let highest = highest_level_plus_2_5_ge_10(&rows);
    (merged_filtered_maps, rows, highest)
}

/// Return the highest `level_floor` whose `delta >= 2.5` count is at least 10,
/// or `0` if no level satisfies the condition.
pub fn highest_level_plus_2_5_ge_10(rows: &[LevelDeltaRow]) -> i64 {
    rows.iter()
        .filter(|r| r.plus_2_5_count >= PLUS_2_5_THRESHOLD)
        .map(|r| r.level_floor)
        .max()
        .unwrap_or(0)
}

/// Extract plays from the provided osu! and/or Malody V directories and compute
/// filtered delta statistics grouped by `level_floor`.
pub fn analyze_directories(
    osu_dir: Option<&Path>,
    malody_dir: Option<&Path>,
) -> Result<AnalyzeResult> {
    if osu_dir.is_none() && malody_dir.is_none() {
        bail!("请至少提供一个有效的 osu! 或 Malody V 目录");
    }
    let mut plays = Vec::new();
    let mut osu_play_count = 0;
    let mut malody_play_count = 0;

    if let Some(osu) = osu_dir {
        validate_osu_dir(osu)?;
        let songs_dir = osu.join("Songs");
        ensure!(
            songs_dir.is_dir(),
            "osu! 谱面目录不存在：{}",
            songs_dir.display()
        );
        let osu_plays = backend::extract_osu(osu, &songs_dir)?;
        osu_play_count = osu_plays.len();
        plays.extend(osu_plays);
    }

    if let Some(malody) = malody_dir {
        validate_malody_dir(malody)?;
        let malody_plays = backend::extract_malody(malody)?;
        malody_play_count = malody_plays.len();
        plays.extend(malody_plays);
    }

    let (merged_filtered_maps, rows, highest_level_plus_2_5_ge_10) =
        summarize_filtered_deltas(&plays);
    Ok(AnalyzeResult {
        osu_play_count,
        malody_play_count,
        merged_filtered_maps,
        rows,
        highest_level_plus_2_5_ge_10,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highest_level_threshold_returns_zero_when_none_qualify() {
        let rows = vec![
            LevelDeltaRow {
                level_floor: 11,
                total_count: 9,
                delta_counts: [0, 0, 0, 0, 0, 5, 4, 0, 0, 0],
                plus_2_5_count: 9,
            },
            LevelDeltaRow {
                level_floor: 12,
                total_count: 20,
                delta_counts: [5, 5, 5, 5, 0, 0, 0, 0, 0, 0],
                plus_2_5_count: 0,
            },
        ];
        assert_eq!(highest_level_plus_2_5_ge_10(&rows), 0);
    }

    #[test]
    fn highest_level_threshold_picks_max_qualifying_level() {
        let rows = vec![
            LevelDeltaRow {
                level_floor: 10,
                total_count: 12,
                delta_counts: [0, 0, 0, 0, 0, 6, 4, 2, 0, 0],
                plus_2_5_count: 12,
            },
            LevelDeltaRow {
                level_floor: 13,
                total_count: 15,
                delta_counts: [2, 3, 0, 0, 0, 7, 2, 1, 0, 0],
                plus_2_5_count: 10,
            },
            LevelDeltaRow {
                level_floor: 14,
                total_count: 15,
                delta_counts: [3, 3, 0, 0, 0, 9, 0, 0, 0, 0],
                plus_2_5_count: 9,
            },
        ];
        assert_eq!(highest_level_plus_2_5_ge_10(&rows), 13);
    }
}
