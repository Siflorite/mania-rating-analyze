mod backend;
mod malody_counter;
mod report;

use anyhow::{Context, Result, bail};
use std::{
    env,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
};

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

const HELP: &str = "用法：mania-rating-analyze [--osu-dir <osu! stable 安装目录>] [--songs-dir <谱面目录>] [--malody-dir <MalodyV 安装目录>] [--osu-only | --malody-only] [--no-filter] [--out <输出目录>]\n\n默认从 Windows 注册表自动定位 osu! stable 与 MalodyV，按 (hash, 谱面后缀) 合并统计 6K 最佳成绩。输出到本程序旁的 rating_analyze_output，文件名带本地生成时间。";

#[cfg(windows)]
fn detect_osu_dir() -> Option<PathBuf> {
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
        dir.join("osu!.db").is_file().then(|| dir.to_path_buf())
    })
}

#[cfg(not(windows))]
fn detect_osu_dir() -> Option<PathBuf> {
    None
}

fn is_valid_malody_dir(dir: &Path) -> bool {
    dir.is_dir()
        && (dir.join("Malody V.exe").is_file()
            || (dir.join("replay").is_dir() && dir.join("chart").is_dir()))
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
                    if is_valid_malody_dir(&dir) {
                        return Some(dir);
                    }
                }
            }
        }
    }
    None
}

#[cfg(windows)]
fn detect_malody_dir() -> Option<PathBuf> {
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
                if is_valid_malody_dir(&dir) {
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
fn detect_malody_dir() -> Option<PathBuf> {
    None
}

struct Options {
    osu: Option<(PathBuf, PathBuf)>,
    malody: Option<PathBuf>,
    out: PathBuf,
    apply_filter: bool,
}

fn options(mut args: impl Iterator<Item = OsString>) -> Result<Option<Options>> {
    let (mut osu, mut songs, mut malody, mut out) = (None, None, None, None);
    let (mut osu_only, mut malody_only, mut no_filter) = (false, false, false);
    while let Some(arg) = args.next() {
        let dest = match arg.to_str() {
            Some("-h" | "--help") => return Ok(None),
            Some("--osu-only") => {
                osu_only = true;
                continue;
            }
            Some("--malody-only") => {
                malody_only = true;
                continue;
            }
            Some("--no-filter") => {
                no_filter = true;
                continue;
            }
            Some("--osu-dir") => &mut osu,
            Some("--songs-dir") => &mut songs,
            Some("--malody-dir") => &mut malody,
            Some("--out") => &mut out,
            _ => bail!("未知参数：{}\n{HELP}", arg.to_string_lossy()),
        };
        let value = args
            .next()
            .filter(|v| !v.is_empty() && !v.to_string_lossy().starts_with("--"))
            .with_context(|| format!("{} 需要目录路径", arg.to_string_lossy()))?;
        if dest.replace(PathBuf::from(value)).is_some() {
            bail!("重复参数：{}", arg.to_string_lossy());
        }
    }
    if osu_only && malody_only {
        bail!("--osu-only 与 --malody-only 不能同时使用");
    }

    let osu_explicit = osu.is_some() || osu_only;
    let osu_pair = if malody_only {
        None
    } else {
        match osu.or_else(detect_osu_dir) {
            Some(dir) => {
                let songs_dir = songs.unwrap_or_else(|| dir.join("Songs"));
                Some((dir, songs_dir))
            }
            None if osu_explicit => {
                bail!("无法自动定位 osu!.db，请用 --osu-dir 指定 osu! stable 安装目录");
            }
            None => None,
        }
    };

    let malody_explicit = malody.is_some() || malody_only;
    let malody_dir = if osu_only {
        None
    } else {
        match malody.or_else(detect_malody_dir) {
            Some(dir) => Some(dir),
            None if malody_explicit => {
                bail!("无法自动定位 MalodyV 安装目录，请用 --malody-dir 指定");
            }
            None => None,
        }
    };

    if osu_pair.is_none() && malody_dir.is_none() {
        bail!("未能自动定位 osu! stable 或 MalodyV 安装目录，请用 --osu-dir 或 --malody-dir 指定");
    }

    let out = match out {
        Some(out) => out,
        None => env::current_exe()?
            .parent()
            .context("无法定位本程序目录，请使用 --out")?
            .join("rating_analyze_output"),
    };
    Ok(Some(Options {
        osu: osu_pair,
        malody: malody_dir,
        out,
        apply_filter: !no_filter,
    }))
}

fn main() -> Result<()> {
    let Some(opts) = options(env::args_os().skip(1))? else {
        println!("{HELP}");
        return Ok(());
    };
    let mut plays = Vec::new();
    if let Some((osu_dir, songs_dir)) = &opts.osu {
        if !songs_dir.is_dir() {
            bail!(
                "谱面目录不存在：{}（可用 --songs-dir 指定）",
                songs_dir.display()
            );
        }
        let osu_plays = backend::extract_osu(osu_dir, songs_dir)?;
        println!(
            "osu! 有效游玩记录：{}（目录：{}）",
            osu_plays.len(),
            osu_dir.display()
        );
        plays.extend(osu_plays);
    }
    if let Some(malody_dir) = &opts.malody {
        let malody_plays = backend::extract_malody(malody_dir)?;
        println!(
            "MalodyV 有效游玩记录：{}（目录：{}）",
            malody_plays.len(),
            malody_dir.display()
        );
        plays.extend(malody_plays);
    }
    report::export(&plays, &opts.out, opts.apply_filter)?;
    println!(
        "总有效游玩记录：{}；输出目录：{}",
        plays.len(),
        opts.out.display()
    );
    Ok(())
}
