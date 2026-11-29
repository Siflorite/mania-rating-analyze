use anyhow::{Context, Result, bail};
use mania_rating_analyze::{
    DataSource, backend, detect_malody_dir, detect_osu_dir, export_malody_snapshot,
    export_osu_snapshot, load_malody_source, load_osu_source, report,
};
use std::{env, ffi::OsString, path::PathBuf};

const HELP: &str = "用法：mania-rating-analyze [--osu-dir <目录> | --osu-json <JSON>] [--songs-dir <谱面目录>] [--malody-dir <目录> | --malody-json <JSON>] [--osu-only | --malody-only] [--export-osu-json <JSON>] [--export-malody-json <JSON>] [--no-filter] [--out <输出目录>]\n\n默认从 Windows 注册表自动定位 osu! stable 与 MalodyV，按 (hash, 谱面后缀) 合并统计 6K 最佳成绩；支持用 JSON 快照替代任意一方目录，或仅统计单一数据源。";

struct Options {
    osu: Option<DataSource>,
    songs: Option<PathBuf>,
    malody: Option<DataSource>,
    export_osu_json: Option<PathBuf>,
    export_malody_json: Option<PathBuf>,
    out: PathBuf,
    apply_filter: bool,
}

fn options(mut args: impl Iterator<Item = OsString>) -> Result<Option<Options>> {
    let (mut osu_dir, mut osu_json, mut songs) = (None, None, None);
    let (mut malody_dir, mut malody_json, mut out) = (None, None, None);
    let (mut export_osu_json, mut export_malody_json) = (None, None);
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
            Some("--osu-dir") => &mut osu_dir,
            Some("--osu-json") => &mut osu_json,
            Some("--songs-dir") => &mut songs,
            Some("--malody-dir") => &mut malody_dir,
            Some("--malody-json") => &mut malody_json,
            Some("--export-osu-json") => &mut export_osu_json,
            Some("--export-malody-json") => &mut export_malody_json,
            Some("--out") => &mut out,
            _ => bail!("未知参数：{}\n{HELP}", arg.to_string_lossy()),
        };
        let value = args
            .next()
            .filter(|v| !v.is_empty() && !v.to_string_lossy().starts_with("--"))
            .with_context(|| format!("{} 需要路径参数", arg.to_string_lossy()))?;
        if dest.replace(PathBuf::from(value)).is_some() {
            bail!("重复参数：{}", arg.to_string_lossy());
        }
    }
    if osu_only && malody_only {
        bail!("--osu-only 与 --malody-only 不能同时使用");
    }
    if osu_dir.is_some() && osu_json.is_some() {
        bail!("--osu-dir 与 --osu-json 不能同时使用");
    }
    if malody_dir.is_some() && malody_json.is_some() {
        bail!("--malody-dir 与 --malody-json 不能同时使用");
    }

    let osu_explicit = osu_dir.is_some() || osu_json.is_some() || osu_only || export_osu_json.is_some();
    let osu = if malody_only {
        None
    } else if let Some(json) = osu_json {
        Some(DataSource::JsonFile(json))
    } else {
        match osu_dir.or_else(detect_osu_dir) {
            Some(dir) => Some(DataSource::Directory(dir)),
            None if osu_explicit => {
                bail!("无法自动定位 osu!.db，请用 --osu-dir 指定 osu! stable 安装目录或用 --osu-json 指定快照");
            }
            None => None,
        }
    };

    let malody_explicit =
        malody_dir.is_some() || malody_json.is_some() || malody_only || export_malody_json.is_some();
    let malody = if osu_only {
        None
    } else if let Some(json) = malody_json {
        Some(DataSource::JsonFile(json))
    } else {
        match malody_dir.or_else(detect_malody_dir) {
            Some(dir) => Some(DataSource::Directory(dir)),
            None if malody_explicit => {
                bail!("无法自动定位 MalodyV 安装目录，请用 --malody-dir 指定目录或用 --malody-json 指定快照");
            }
            None => None,
        }
    };

    if osu.is_none() && malody.is_none() {
        bail!("未能自动定位 osu! stable 或 MalodyV 安装目录，请用 --osu-dir/--osu-json 或 --malody-dir/--malody-json 指定");
    }

    let out = match out {
        Some(out) => out,
        None => env::current_exe()?
            .parent()
            .context("无法定位本程序目录，请使用 --out")?
            .join("rating_analyze_output"),
    };
    Ok(Some(Options {
        osu,
        songs,
        malody,
        export_osu_json,
        export_malody_json,
        out,
        apply_filter: !no_filter,
    }))
}

fn main() -> Result<()> {
    let Some(opts) = options(env::args_os().skip(1))? else {
        println!("{HELP}");
        return Ok(());
    };

    if let Some(json_out) = &opts.export_osu_json {
        let Some(DataSource::Directory(dir)) = &opts.osu else {
            bail!("--export-osu-json 需要有效的 osu! 目录");
        };
        let count = export_osu_snapshot(dir, json_out)?;
        println!("已导出 osu! JSON 快照：{}（{} 条记录）", json_out.display(), count);
    }
    if let Some(json_out) = &opts.export_malody_json {
        let Some(DataSource::Directory(dir)) = &opts.malody else {
            bail!("--export-malody-json 需要有效的 MalodyV 目录");
        };
        let count = export_malody_snapshot(dir, json_out)?;
        println!(
            "已导出 MalodyV JSON 快照：{}（{} 条记录）",
            json_out.display(),
            count
        );
    }
    if opts.export_osu_json.is_some() || opts.export_malody_json.is_some() {
        return Ok(());
    }

    let mut plays = Vec::new();
    if let Some(osu_src) = &opts.osu {
        let osu_plays = match (osu_src, &opts.songs) {
            (DataSource::Directory(dir), Some(songs_dir)) => {
                if !songs_dir.is_dir() {
                    bail!(
                        "谱面目录不存在：{}（可用 --songs-dir 指定）",
                        songs_dir.display()
                    );
                }
                backend::extract_osu(dir, songs_dir)?
            }
            _ => load_osu_source(osu_src)?,
        };
        println!(
            "osu! 有效游玩记录：{}（来源：{}）",
            osu_plays.len(),
            osu_src.path().display()
        );
        plays.extend(osu_plays);
    }
    if let Some(malody_src) = &opts.malody {
        let malody_plays = load_malody_source(malody_src)?;
        println!(
            "MalodyV 有效游玩记录：{}（来源：{}）",
            malody_plays.len(),
            malody_src.path().display()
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
