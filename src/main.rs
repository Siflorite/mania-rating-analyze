use anyhow::{Context, Result, bail};
use mania_rating_analyze::{backend, detect_malody_dir, detect_osu_dir, report};
use std::{env, ffi::OsString, path::PathBuf};

const HELP: &str = "用法：mania-rating-analyze [--osu-dir <osu! stable 安装目录>] [--songs-dir <谱面目录>] [--malody-dir <MalodyV 安装目录>] [--osu-only | --malody-only] [--no-filter] [--out <输出目录>]\n\n默认从 Windows 注册表自动定位 osu! stable 与 MalodyV，按 (hash, 谱面后缀) 合并统计 6K 最佳成绩。输出到本程序旁的 rating_analyze_output，文件名带本地生成时间。";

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
