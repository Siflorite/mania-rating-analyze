use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, ensure};
use chrono::{DateTime, SecondsFormat, Utc};
use mania_converter::malody::McData;
use mania_converter::osu::{
    OsuDataLegacy, OsuDataV128, OsuHitObjectLegacy, OsuMisc, calculate_from_data,
};
use osu_db::{Listing, Mod, ModSet, Mode, ScoreList};
use rayon::prelude::*;
use walkdir::WalkDir;

use crate::Play;
use crate::malody_counter::{self, CountedReplay, MOD_DASH, MOD_RUSH, MOD_SLOW, ReplayCounter};

const SCORE_V2: u32 = 1 << 29;

fn accuracies(j: [u32; 6], mods: ModSet) -> Option<(f64, f64)> {
    // Widen each replay counter before summing (the DB stores them as u16).
    let total = f64::from(j.iter().sum::<u32>());
    if total == 0.0 {
        return None;
    }
    let [max, n300, n200, n100, n50, _] = j.map(f64::from);
    let weighted = |max_weight: f64| {
        max_weight * max + 300.0 * n300 + 200.0 * n200 + 100.0 * n100 + 50.0 * n50
    };
    let acc = if mods.bits() & SCORE_V2 != 0 {
        weighted(305.0) / (3.05 * total)
    } else {
        weighted(300.0) / (3.0 * total)
    };
    Some((acc, weighted(310.0) / (3.1 * total)))
}

fn calc_rating(level: f64, acc: f64) -> f64 {
    let lower = (level - 3.0).max(0.0);
    if !(0.0..=100.0).contains(&acc) || acc <= 80.0 {
        0.0
    } else if acc <= 93.0 {
        lower * (acc - 80.0) / 13.0
    } else if acc <= 96.0 {
        (level - lower) * (acc - 93.0) / 3.0 + lower
    } else if acc <= 98.0 {
        let x = acc - 96.0;
        1.5 * x / (3.0 - x / 2.0) + level
    } else if acc <= 99.5 {
        let x = (acc - 98.0) / 1.5;
        2.0 * x * 2.0 / (3.0 - x) + level + 1.5
    } else {
        let x = (acc - 99.5) * 2.0;
        x * 2.0 / (3.0 - x) + level + 3.5
    }
}

#[derive(Clone, Copy)]
enum Variant {
    Normal,
    Hr,
    Ht,
    Dt,
}

fn variant(mods: ModSet) -> Variant {
    // As in the GUI, speed-mod SR uses original OD even when HR is set.
    if mods.contains(Mod::HalfTime) {
        Variant::Ht
    } else if mods.contains(Mod::DoubleTime) || mods.contains(Mod::Nightcore) {
        Variant::Dt
    } else if mods.contains(Mod::HardRock) {
        Variant::Hr
    } else {
        Variant::Normal
    }
}

struct Score {
    player: String,
    mods: ModSet,
    time: String,
    judgments: [u32; 6],
    acc: f64,
    rating_acc: f64,
}

fn rate_map(path: &Path, hash: &str, scores: Vec<Score>) -> Result<Vec<Play>> {
    let mut data =
        OsuDataV128::from_file(path.to_str().context("non-UTF-8 map path")?)?.to_legacy();
    ensure!(
        data.misc.circle_size == 6 && !data.notes.is_empty(),
        "not a nonempty 6K chart"
    );
    let info = data.get_beatmap_info(false);
    let artist = info
        .artist_unicode
        .filter(|s| !s.is_empty())
        .unwrap_or(info.artist);
    let title = info
        .title_unicode
        .filter(|s| !s.is_empty())
        .unwrap_or(info.title);
    let mut levels = [None; 4];
    let mut plays = Vec::with_capacity(scores.len());
    for score in scores {
        let v = variant(score.mods);
        let level = match levels[v as usize] {
            Some(value) => value,
            None => {
                let sr = match v {
                    Variant::Normal => calculate_from_data(&data, 1.0)?,
                    Variant::Ht => calculate_from_data(&data, 0.75)?,
                    Variant::Dt => calculate_from_data(&data, 1.5)?,
                    Variant::Hr => {
                        let od = data.misc.od;
                        let window = 64.5 - (od * 3.0).ceil();
                        data.misc.od = (64.5 - window / 1.4) / 3.0;
                        let sr = calculate_from_data(&data, 1.0)?;
                        data.misc.od = od;
                        sr
                    }
                };
                ensure!(sr.is_finite(), "non-finite star rating");
                let value = sr * 200.0 / 81.0 + 7.0 / 6.0;
                levels[v as usize] = Some(value);
                value
            }
        };
        plays.push(Play {
            hash: hash.to_ascii_lowercase(),
            chart_ext: ".osu".to_owned(),
            source: "osu".to_owned(),
            artist: artist.clone(),
            title: title.clone(),
            creator: info.creator.clone(),
            version: info.version.clone(),
            player: score.player,
            time: score.time,
            mods: score.mods.bits(),
            notes: info.note_count,
            lns: info.ln_count,
            judgments: score.judgments,
            acc: score.acc,
            rating_acc: score.rating_acc,
            level,
            rating: calc_rating(level, score.rating_acc),
        });
    }
    Ok(plays)
}

pub fn extract_osu(osu_dir: &Path, songs_dir: &Path) -> Result<Vec<Play>> {
    let db = osu_dir.join("osu!.db");
    let listing = Listing::from_file(&db).with_context(|| format!("read {}", db.display()))?;
    let mut maps: BTreeMap<String, (PathBuf, Vec<Score>)> = BTreeMap::new();
    for map in listing.beatmaps {
        if map.circle_size == 6.0 && map.mode == Mode::Mania {
            match (map.hash, map.folder_name, map.file_name) {
                (Some(hash), Some(folder), Some(file)) => {
                    maps.insert(
                        hash.to_ascii_lowercase(),
                        (songs_dir.join(folder).join(file), Vec::new()),
                    );
                }
                fields => eprintln!("Skipping 6K map with incomplete index entry: {fields:?}"),
            }
        }
    }

    let db = osu_dir.join("scores.db");
    let scores = ScoreList::from_file(&db).with_context(|| format!("read {}", db.display()))?;
    for replay in scores.beatmaps.into_iter().flat_map(|b| b.scores) {
        if replay.mode != Mode::Mania
            || replay.mods.contains(Mod::Random)
            || replay.mods.contains(Mod::Easy)
        {
            continue;
        }
        let (Some(hash), Some(player)) = (replay.beatmap_hash, replay.player_name) else {
            continue;
        };
        let Some((_, plays)) = maps.get_mut(&hash.to_ascii_lowercase()) else {
            continue;
        };
        let judgments = [
            replay.count_geki,
            replay.count_300,
            replay.count_katsu,
            replay.count_100,
            replay.count_50,
            replay.count_miss,
        ]
        .map(u32::from);
        if let Some((acc, rating_acc)) = accuracies(judgments, replay.mods) {
            plays.push(Score {
                player,
                mods: replay.mods,
                judgments,
                acc,
                rating_acc,
                time: replay.timestamp.to_rfc3339_opts(SecondsFormat::Nanos, true),
            });
        }
    }

    let played: Vec<_> = maps
        .into_iter()
        .filter(|(_, (_, s))| !s.is_empty())
        .collect();
    let batches: Vec<_> = played
        .into_par_iter()
        .map(|(hash, (path, scores))| {
            // Some malformed charts can panic inside the pinned SR implementation.
            // Isolate the converter so one such chart does not discard other maps.
            match std::panic::catch_unwind(|| rate_map(&path, &hash, scores)) {
                Ok(Ok(plays)) => return plays,
                Ok(Err(e)) => eprintln!("Skipping map {hash} ({}): {e:#}", path.display()),
                Err(_) => eprintln!(
                    "Skipping map {hash} ({}): converter panicked",
                    path.display()
                ),
            }
            Vec::new()
        })
        .collect();
    Ok(batches.into_iter().flatten().collect())
}

fn malody_speed_slot(mod_mask: u32) -> usize {
    match mod_mask & malody_counter::MOD_SPEED_MASK {
        MOD_SLOW => 1,
        MOD_DASH => 2,
        MOD_RUSH => 3,
        _ => 0,
    }
}

fn fallback_mc_to_osu_data(
    chart_path: &Path,
    chart: &malody_counter::Chart,
    od: f64,
) -> Result<OsuDataLegacy> {
    let raw = fs::read_to_string(chart_path)
        .with_context(|| format!("read {}", chart_path.display()))?;
    let raw = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let json: serde_json::Value = serde_json::from_str(raw)?;
    let meta = json.get("meta");
    let song = meta.and_then(|m| m.get("song"));
    let get_str = |obj: Option<&serde_json::Value>, key: &str| -> String {
        obj.and_then(|o| o.get(key))
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    let title = get_str(song, "title");
    let title_unicode = {
        let org = get_str(song, "titleorg");
        if org.is_empty() { title.clone() } else { org }
    };
    let artist = get_str(song, "artist");
    let artist_unicode = {
        let org = get_str(song, "artistorg");
        if org.is_empty() { artist.clone() } else { org }
    };
    let factor = 512.0 / chart.columns as f64;
    let min_time = chart
        .notes
        .iter()
        .map(|n| n.start_ms)
        .min()
        .unwrap_or(0)
        .min(0);
    let shift = -min_time;
    let notes = chart
        .notes
        .iter()
        .map(|n| OsuHitObjectLegacy {
            x_pos: ((n.column as f64 + 0.5) * factor).floor() as u32,
            time: (n.start_ms + shift) as u32,
            end_time: n.end_ms.map(|e| (e + shift) as u32),
            volume: 0,
            hitsound: None,
        })
        .collect();
    Ok(OsuDataLegacy {
        misc: OsuMisc {
            audio_file_name: String::new(),
            preview_time: -1,
            title,
            title_unicode,
            artist,
            artist_unicode,
            creator: get_str(meta, "creator"),
            version: get_str(meta, "version"),
            beatmap_id: 0,
            beatmap_set_id: -1,
            circle_size: chart.columns as u32,
            od,
            background: get_str(meta, "background"),
        },
        storyboard_samples: Vec::new(),
        timings: Vec::new(),
        notes,
    })
}

fn strip_osu_lns(data: &mut OsuDataLegacy) {
    for note in &mut data.notes {
        note.end_time = None;
    }
}

fn load_malody_osu_data(
    chart_path: &Path,
    chart_ext: &str,
    chart: &malody_counter::Chart,
    od: f64,
) -> Result<OsuDataLegacy> {
    let path_str = chart_path.to_str().context("non-UTF-8 map path")?;
    let mut data = if chart_ext == ".osu" {
        let mut data = OsuDataV128::from_file(path_str)?.to_legacy();
        data.misc.od = od;
        data
    } else {
        // Load .mc directly into memory via mania-converter's McData::from_file + to_osu_data.
        let converted = std::panic::catch_unwind(|| -> Result<OsuDataLegacy> {
            let mut data = McData::from_file(path_str)?.to_osu_data()?;
            data.misc.od = od;
            Ok(data)
        });
        match converted {
            Ok(Ok(data)) if data.misc.circle_size == 6 && !data.notes.is_empty() => data,
            Ok(Err(e)) => {
                eprintln!(
                    "McData::from_file/to_osu_data fallback for {}: {e:#}",
                    chart_path.display()
                );
                fallback_mc_to_osu_data(chart_path, chart, od)?
            }
            Ok(Ok(_)) => fallback_mc_to_osu_data(chart_path, chart, od)?,
            Err(_) => {
                eprintln!(
                    "McData::from_file/to_osu_data panicked for {}; using fallback",
                    chart_path.display()
                );
                fallback_mc_to_osu_data(chart_path, chart, od)?
            }
        }
    };
    // Malody charts are evaluated in no-LN mode: convert all LNs into regular notes at start time.
    strip_osu_lns(&mut data);
    Ok(data)
}

fn format_malody_time(replay_path: &Path, timestamp: Option<i64>) -> String {
    if let Some(ts) = timestamp {
        if let Some(dt) = DateTime::<Utc>::from_timestamp(ts, 0) {
            return dt.to_rfc3339_opts(SecondsFormat::Nanos, true);
        }
    }
    if let Ok(meta) = fs::metadata(replay_path) {
        if let Ok(modified) = meta.modified() {
            let dt: DateTime<Utc> = modified.into();
            return dt.to_rfc3339_opts(SecondsFormat::Nanos, true);
        }
    }
    String::new()
}

fn rate_malody_chart(
    chart_path: &Path,
    hash: &str,
    chart_ext: &str,
    entries: Vec<(PathBuf, CountedReplay)>,
) -> Result<Vec<Play>> {
    let first = entries
        .first()
        .ok_or_else(|| anyhow!("no replays for chart"))?;
    let data = load_malody_osu_data(chart_path, chart_ext, &first.1.chart, first.1.od)?;
    ensure!(
        data.misc.circle_size == 6 && !data.notes.is_empty(),
        "not a nonempty 6K chart"
    );
    let info = data.get_beatmap_info(false);
    let chart_artist = info
        .artist_unicode
        .filter(|s| !s.is_empty())
        .unwrap_or(info.artist);
    let chart_title = info
        .title_unicode
        .filter(|s| !s.is_empty())
        .unwrap_or(info.title);

    let mut levels = [None; 4];
    let mut plays = Vec::with_capacity(entries.len());
    for (replay_path, counted) in entries {
        let Some((acc, rating_acc)) = accuracies(counted.counts, ModSet(0)) else {
            continue;
        };
        let slot = malody_speed_slot(counted.replay.mod_mask);
        let level = match levels[slot] {
            Some(value) => value,
            None => {
                let speed = malody_counter::speed_factor(counted.replay.mod_mask);
                let sr = calculate_from_data(&data, speed)?;
                ensure!(sr.is_finite(), "non-finite star rating");
                let value = sr * 200.0 / 81.0 + 7.0 / 6.0;
                levels[slot] = Some(value);
                value
            }
        };
        let artist = if chart_artist.is_empty() {
            counted.replay.artist.clone()
        } else {
            chart_artist.clone()
        };
        let title = if chart_title.is_empty() {
            counted.replay.title.clone()
        } else {
            chart_title.clone()
        };
        let creator = if info.creator.is_empty() {
            counted.replay.creator.clone()
        } else {
            info.creator.clone()
        };
        let version = if info.version.is_empty() {
            counted.replay.version.clone()
        } else {
            info.version.clone()
        };
        let player = if counted.replay.player.is_empty() {
            "Malody".to_owned()
        } else {
            counted.replay.player.clone()
        };
        let time = format_malody_time(&replay_path, counted.replay.timestamp);
        plays.push(Play {
            hash: hash.to_owned(),
            chart_ext: chart_ext.to_owned(),
            source: "malody".to_owned(),
            artist,
            title,
            creator,
            version,
            player,
            time,
            mods: counted.replay.mod_mask,
            notes: info.note_count,
            lns: info.ln_count,
            judgments: counted.counts,
            acc,
            rating_acc,
            level,
            rating: calc_rating(level, rating_acc),
        });
    }
    Ok(plays)
}

pub fn extract_malody(malody_dir: &Path) -> Result<Vec<Play>> {
    let replay_dir = malody_dir.join("replay");
    let chart_dir = malody_dir.join("chart");
    ensure!(
        replay_dir.is_dir(),
        "MalodyV replay 目录不存在：{}",
        replay_dir.display()
    );
    ensure!(
        chart_dir.is_dir(),
        "MalodyV chart 目录不存在：{}",
        chart_dir.display()
    );

    let mut replay_files: Vec<PathBuf> = WalkDir::new(&replay_dir)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .map(|e| e.into_path())
        .filter(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("mrv"))
        })
        .collect();
    replay_files.sort();

    let mut counter = ReplayCounter::new(Some(chart_dir), 8.0)?;
    let mut grouped: BTreeMap<(PathBuf, String, String), Vec<(PathBuf, CountedReplay)>> =
        BTreeMap::new();
    for replay_path in replay_files {
        match counter.count_without_lns(&replay_path, None, None) {
            Ok(counted) => {
                if counted.chart.columns != 6 {
                    continue;
                }
                let key = (
                    counted.chart_path.clone(),
                    counted.replay.chart_hash.clone(),
                    counted.chart_ext.clone(),
                );
                grouped.entry(key).or_default().push((replay_path, counted));
            }
            Err(e) => {
                eprintln!(
                    "Skipping Malody replay {}: {e:#}",
                    replay_path.display()
                );
            }
        }
    }

    let groups: Vec<_> = grouped.into_iter().collect();
    let batches: Vec<_> = groups
        .into_par_iter()
        .map(|((chart_path, hash, chart_ext), entries)| {
            match std::panic::catch_unwind(|| {
                rate_malody_chart(&chart_path, &hash, &chart_ext, entries)
            }) {
                Ok(Ok(plays)) => return plays,
                Ok(Err(e)) => eprintln!(
                    "Skipping Malody chart {hash} ({}): {e:#}",
                    chart_path.display()
                ),
                Err(_) => eprintln!(
                    "Skipping Malody chart {hash} ({}): converter panicked",
                    chart_path.display()
                ),
            }
            Vec::new()
        })
        .collect();
    Ok(batches.into_iter().flatten().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn judgment_weights_and_large_counts() {
        let j = [40_000, 40_000, 0, 0, 0, 0];
        let (v1, r1) = accuracies(j, ModSet(0)).unwrap();
        let (v2, r2) = accuracies(j, ModSet(SCORE_V2)).unwrap();
        assert_eq!(v1, 100.0);
        assert!((v2 - 60500.0 / 610.0).abs() < 1e-10);
        assert!((r1 - 61000.0 / 620.0).abs() < 1e-10);
        assert_eq!(r1, r2);
        assert_eq!(accuracies([0; 6], ModSet(0)), None);
    }

    #[test]
    fn rating_breakpoints() {
        for (acc, expected) in [
            (80.0, 0.0),
            (93.0, 7.0),
            (96.0, 10.0),
            (98.0, 11.5),
            (99.5, 13.5),
            (100.0, 14.5),
        ] {
            assert_eq!(calc_rating(10.0, acc), expected);
        }
        assert_eq!(calc_rating(2.0, 93.0), 0.0);
    }

    #[test]
    fn speed_mod_precedence() {
        assert!(matches!(variant(ModSet((1 << 4) | (1 << 9))), Variant::Dt));
        assert!(matches!(variant(ModSet((1 << 6) | (1 << 8))), Variant::Ht));
        assert!(matches!(variant(ModSet(1 << 4)), Variant::Hr));
    }
}
