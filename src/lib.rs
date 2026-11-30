pub mod backend;
pub mod malody_counter;
pub mod report;

use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};

pub const DELTA_BINS: usize = 10;
pub const DELTA_BIN_LABELS: [&str; DELTA_BINS] =
    ["0", "0.5", "1", "1.5", "2", "2.5", "3", "3.5", "4", "4.5"];
pub const PLUS_2_5_BIN_START: usize = 5;
pub const TOP10_COUNT: usize = 10;
pub const TOP10_MEAN_THRESHOLD: f64 = 2.5;
pub const SNAPSHOT_VERSION: u32 = 1;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlaySnapshot {
    pub version: u32,
    /// `"osu"` or `"malody"`
    pub source: String,
    pub exported_at: String,
    pub plays: Vec<Play>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DataSource {
    Directory(PathBuf),
    JsonFile(PathBuf),
}

impl DataSource {
    pub fn path(&self) -> &Path {
        match self {
            Self::Directory(p) | Self::JsonFile(p) => p,
        }
    }

    pub fn as_directory(&self) -> Option<&Path> {
        match self {
            Self::Directory(p) => Some(p),
            Self::JsonFile(_) => None,
        }
    }

    pub fn is_json(&self) -> bool {
        matches!(self, Self::JsonFile(_))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct LevelDeltaRow {
    pub level_floor: i64,
    pub total_count: usize,
    pub delta_counts: [usize; DELTA_BINS],
    /// Mean of the highest 10 positive (`delta > 0`) deltas in this level floor,
    /// or `None` when fewer than 10 scores have `delta > 0`.
    pub top10_mean_delta: Option<f64>,
}

#[derive(Clone, Debug)]
pub struct AnalyzeResult {
    pub osu_play_count: usize,
    pub malody_play_count: usize,
    pub merged_filtered_maps: usize,
    pub rows: Vec<LevelDeltaRow>,
    pub highest_level_top10_ge_2_5: i64,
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

/// Load and validate an exported JSON play snapshot.
/// If `expected_source` is `Some("osu")` or `Some("malody")`, verifies that the
/// snapshot's `source` field matches.
pub fn load_snapshot(path: &Path, expected_source: Option<&str>) -> Result<PlaySnapshot> {
    let raw = fs::read_to_string(path).with_context(|| format!("读取 JSON 失败：{}", path.display()))?;
    let raw = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let mut snapshot: PlaySnapshot = serde_json::from_str(raw)
        .with_context(|| format!("JSON 格式无效：{}", path.display()))?;
    ensure!(
        snapshot.version == SNAPSHOT_VERSION,
        "不支持的快照版本：{}（期望 {}）",
        snapshot.version,
        SNAPSHOT_VERSION
    );
    ensure!(
        matches!(snapshot.source.as_str(), "osu" | "malody"),
        "未知的快照数据源类型：{}",
        snapshot.source
    );
    if let Some(expected) = expected_source {
        ensure!(
            snapshot.source == expected,
            "快照数据源不匹配：文件为 {}，当前位置需要 {}",
            snapshot.source,
            expected
        );
    }
    for (i, p) in snapshot.plays.iter_mut().enumerate() {
        ensure!(
            p.acc.is_finite()
                && p.rating_acc.is_finite()
                && p.level.is_finite()
                && p.rating.is_finite(),
            "快照第 {} 条记录存在非有限数值",
            i + 1
        );
        p.hash = p.hash.to_ascii_lowercase();
        if p.source.is_empty() {
            p.source = snapshot.source.clone();
        }
        if p.chart_ext.is_empty() {
            p.chart_ext = if snapshot.source == "osu" {
                ".osu".to_owned()
            } else {
                ".mc".to_owned()
            };
        }
    }
    Ok(snapshot)
}

pub fn save_snapshot(path: &Path, source: &str, plays: Vec<Play>) -> Result<usize> {
    let count = plays.len();
    let snapshot = PlaySnapshot {
        version: SNAPSHOT_VERSION,
        source: source.to_owned(),
        exported_at: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
        plays,
    };
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .with_context(|| format!("创建输出目录失败：{}", parent.display()))?;
        }
    }
    let json = serde_json::to_string_pretty(&snapshot).context("序列化 JSON 快照失败")?;
    fs::write(path, json).with_context(|| format!("写入 JSON 失败：{}", path.display()))?;
    Ok(count)
}

/// Extract all valid 6K plays from an osu! stable directory and write them to a JSON snapshot.
pub fn export_osu_snapshot(osu_dir: &Path, out_path: &Path) -> Result<usize> {
    validate_osu_dir(osu_dir)?;
    let songs_dir = osu_dir.join("Songs");
    ensure!(
        songs_dir.is_dir(),
        "osu! 谱面目录不存在：{}",
        songs_dir.display()
    );
    let plays = backend::extract_osu(osu_dir, &songs_dir)?;
    save_snapshot(out_path, "osu", plays)
}

/// Extract all valid 6K plays (in no-LN mode) from a Malody V directory and write them to a JSON snapshot.
pub fn export_malody_snapshot(malody_dir: &Path, out_path: &Path) -> Result<usize> {
    validate_malody_dir(malody_dir)?;
    let plays = backend::extract_malody(malody_dir)?;
    save_snapshot(out_path, "malody", plays)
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

/// Apply the standard filter rules (osu!: `rating_acc >= 96.0` and `lns / total <= 25%`;
/// Malody V: no-LN evaluated, `rating_acc >= 96.0`), deduplicate by `(hash, chart_ext)`
/// picking the highest rating, and aggregate delta bin counts per `floor(level)`.
pub fn summarize_filtered_deltas(plays: &[Play]) -> (usize, Vec<LevelDeltaRow>, i64) {
    let rows = report::filtered_level_delta_rows(plays);
    let merged_filtered_maps: usize = rows.iter().map(|r| r.total_count).sum();
    let highest = highest_level_top10_ge_2_5(&rows);
    (merged_filtered_maps, rows, highest)
}

/// Return the highest `level_floor` whose Top10 mean (among scores with `delta > 0`,
/// requiring at least 10 such scores) is at least `+2.5`, or `0` if none qualify.
pub fn highest_level_top10_ge_2_5(rows: &[LevelDeltaRow]) -> i64 {
    rows.iter()
        .filter(|r| r.top10_mean_delta.is_some_and(|m| m >= TOP10_MEAN_THRESHOLD))
        .map(|r| r.level_floor)
        .max()
        .unwrap_or(0)
}

/// Load plays from an osu! directory or exported osu! JSON snapshot.
pub fn load_osu_source(source: &DataSource) -> Result<Vec<Play>> {
    match source {
        DataSource::Directory(osu) => {
            validate_osu_dir(osu)?;
            let songs_dir = osu.join("Songs");
            ensure!(
                songs_dir.is_dir(),
                "osu! 谱面目录不存在：{}",
                songs_dir.display()
            );
            backend::extract_osu(osu, &songs_dir)
        }
        DataSource::JsonFile(json_path) => Ok(load_snapshot(json_path, Some("osu"))?.plays),
    }
}

/// Load plays from a Malody V directory or exported Malody V JSON snapshot.
pub fn load_malody_source(source: &DataSource) -> Result<Vec<Play>> {
    match source {
        DataSource::Directory(malody) => {
            validate_malody_dir(malody)?;
            backend::extract_malody(malody)
        }
        DataSource::JsonFile(json_path) => Ok(load_snapshot(json_path, Some("malody"))?.plays),
    }
}

/// Extract plays from any combination of osu! / Malody V directories or exported JSON
/// snapshots (including a single source) and compute filtered delta statistics.
pub fn analyze_sources(
    osu: Option<&DataSource>,
    malody: Option<&DataSource>,
) -> Result<AnalyzeResult> {
    if osu.is_none() && malody.is_none() {
        bail!("请至少提供一个有效的 osu! 或 Malody V 数据源（目录或 JSON）");
    }
    let mut plays = Vec::new();
    let mut osu_play_count = 0;
    let mut malody_play_count = 0;

    if let Some(osu_src) = osu {
        let osu_plays = load_osu_source(osu_src)?;
        osu_play_count = osu_plays.len();
        plays.extend(osu_plays);
    }

    if let Some(malody_src) = malody {
        let malody_plays = load_malody_source(malody_src)?;
        malody_play_count = malody_plays.len();
        plays.extend(malody_plays);
    }

    let (merged_filtered_maps, rows, highest_level_top10_ge_2_5) =
        summarize_filtered_deltas(&plays);
    Ok(AnalyzeResult {
        osu_play_count,
        malody_play_count,
        merged_filtered_maps,
        rows,
        highest_level_top10_ge_2_5,
    })
}

/// Convenience wrapper for analyzing game installation directories directly.
pub fn analyze_directories(
    osu_dir: Option<&Path>,
    malody_dir: Option<&Path>,
) -> Result<AnalyzeResult> {
    let osu_src = osu_dir.map(|p| DataSource::Directory(p.to_path_buf()));
    let malody_src = malody_dir.map(|p| DataSource::Directory(p.to_path_buf()));
    analyze_sources(osu_src.as_ref(), malody_src.as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highest_level_top10_returns_zero_when_none_qualify() {
        let rows = vec![
            LevelDeltaRow {
                level_floor: 11,
                total_count: 9,
                delta_counts: [0; DELTA_BINS],
                top10_mean_delta: None,
            },
            LevelDeltaRow {
                level_floor: 12,
                total_count: 20,
                delta_counts: [0; DELTA_BINS],
                top10_mean_delta: Some(2.499),
            },
        ];
        assert_eq!(highest_level_top10_ge_2_5(&rows), 0);
    }

    #[test]
    fn highest_level_top10_picks_max_qualifying_level() {
        let rows = vec![
            LevelDeltaRow {
                level_floor: 10,
                total_count: 12,
                delta_counts: [0; DELTA_BINS],
                top10_mean_delta: Some(3.1),
            },
            LevelDeltaRow {
                level_floor: 13,
                total_count: 15,
                delta_counts: [0; DELTA_BINS],
                top10_mean_delta: Some(2.5),
            },
            LevelDeltaRow {
                level_floor: 14,
                total_count: 15,
                delta_counts: [0; DELTA_BINS],
                top10_mean_delta: Some(2.4),
            },
            LevelDeltaRow {
                level_floor: 15,
                total_count: 8,
                delta_counts: [0; DELTA_BINS],
                top10_mean_delta: None,
            },
        ];
        assert_eq!(highest_level_top10_ge_2_5(&rows), 13);
    }

    #[test]
    fn top10_mean_uses_strictly_positive_deltas_and_top_10_only() {
        // 9 positive scores + 5 zero-delta scores => fewer than 10 with delta > 0 => None
        let mut plays = Vec::new();
        for i in 0..9 {
            plays.push(Play {
                hash: format!("pos_{i}"),
                chart_ext: ".osu".into(),
                source: "osu".into(),
                notes: 100,
                lns: 0,
                rating_acc: 99.0,
                level: 11.0,
                rating: 14.0, // delta = +3.0
                ..Play::default()
            });
        }
        for i in 0..5 {
            plays.push(Play {
                hash: format!("zero_{i}"),
                chart_ext: ".osu".into(),
                source: "osu".into(),
                notes: 100,
                lns: 0,
                rating_acc: 96.0,
                level: 11.0,
                rating: 11.0, // delta = 0.0 (not > 0)
                ..Play::default()
            });
        }
        let (_, rows, highest) = summarize_filtered_deltas(&plays);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].top10_mean_delta, None);
        assert_eq!(highest, 0);

        // Add 2 more positive scores (+1.0 and +2.0); top 10 are 9x 3.0 + 1x 2.0 = 29.0 / 10 = 2.9
        for (idx, delta) in [(0, 1.0), (1, 2.0)] {
            plays.push(Play {
                hash: format!("extra_{idx}"),
                chart_ext: ".osu".into(),
                source: "osu".into(),
                notes: 100,
                lns: 0,
                rating_acc: 98.0,
                level: 11.0,
                rating: 11.0 + delta,
                ..Play::default()
            });
        }
        let (_, rows, highest) = summarize_filtered_deltas(&plays);
        assert!((rows[0].top10_mean_delta.unwrap() - 2.9).abs() < 1e-12);
        assert_eq!(highest, 11);
    }

    #[test]
    fn snapshot_roundtrip_single_source_and_source_validation() {
        let tmp = std::env::temp_dir().join(format!(
            "mania_rating_snapshot_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let osu_play = Play {
            hash: "0123456789abcdef0123456789abcdef".into(),
            chart_ext: ".osu".into(),
            source: "osu".into(),
            artist: "Artist".into(),
            title: "Song".into(),
            creator: "Mapper".into(),
            version: "6K".into(),
            player: "P1".into(),
            time: "2026-11-29T00:00:00Z".into(),
            mods: 0,
            notes: 100,
            lns: 10,
            judgments: [90, 20, 0, 0, 0, 0],
            acc: 100.0,
            rating_acc: 99.4,
            level: 11.2,
            rating: 14.5,
        };
        let malody_play = Play {
            hash: "fedcba9876543210fedcba9876543210".into(),
            chart_ext: ".mc".into(),
            source: "malody".into(),
            artist: "Artist2".into(),
            title: "Song2".into(),
            creator: "Mapper2".into(),
            version: "6K".into(),
            player: "P2".into(),
            time: "2026-11-29T00:00:00Z".into(),
            mods: 0,
            notes: 200,
            lns: 0,
            judgments: [180, 20, 0, 0, 0, 0],
            acc: 100.0,
            rating_acc: 99.6,
            level: 12.1,
            rating: 15.8,
        };

        let osu_json = tmp.join("osu.json");
        let malody_json = tmp.join("malody.json");
        assert_eq!(save_snapshot(&osu_json, "osu", vec![osu_play.clone()]).unwrap(), 1);
        assert_eq!(
            save_snapshot(&malody_json, "malody", vec![malody_play.clone()]).unwrap(),
            1
        );

        // Wrong source slot must be rejected
        assert!(load_snapshot(&osu_json, Some("malody")).is_err());
        assert!(load_snapshot(&malody_json, Some("osu")).is_err());

        // Single-source osu JSON works
        let osu_only = analyze_sources(Some(&DataSource::JsonFile(osu_json.clone())), None).unwrap();
        assert_eq!(osu_only.osu_play_count, 1);
        assert_eq!(osu_only.malody_play_count, 0);
        assert_eq!(osu_only.merged_filtered_maps, 1);

        // Single-source malody JSON works
        let malody_only =
            analyze_sources(None, Some(&DataSource::JsonFile(malody_json.clone()))).unwrap();
        assert_eq!(malody_only.osu_play_count, 0);
        assert_eq!(malody_only.malody_play_count, 1);
        assert_eq!(malody_only.merged_filtered_maps, 1);

        // Combined JSONs match direct summarize_filtered_deltas
        let combined = analyze_sources(
            Some(&DataSource::JsonFile(osu_json)),
            Some(&DataSource::JsonFile(malody_json)),
        )
        .unwrap();
        let (direct_maps, direct_rows, direct_highest) =
            summarize_filtered_deltas(&[osu_play, malody_play]);
        assert_eq!(combined.merged_filtered_maps, direct_maps);
        assert_eq!(combined.rows, direct_rows);
        assert_eq!(combined.highest_level_top10_ge_2_5, direct_highest);

        let _ = fs::remove_dir_all(&tmp);
    }
}
