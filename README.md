# mania-rating-analyze

合并统计 **osu! stable** 与 **Malody V** 的 6K 成绩，提供核心 Rust library（`mania-rating-analyze`）、命令行导出工具以及基于 `gpui-kit v0.11.0` 的桌面 GUI（`gui/` 子 workspace）。只读取游戏目录数据，不修改游戏文件。

## 工作区结构

- `.`（`mania-rating-analyze`）：核心库与 CLI
  - `src/lib.rs`：注册表目录探测、目录校验、JSON 快照导出/加载、合并筛选与 `Top10 mean` 统计 API
  - `src/backend.rs`：osu! stable（`osu!.db` + `scores.db`）与 Malody V（`.mrv` + `.mc`/`.osu`）提取及 6K 定数计算
  - `src/malody_counter.rs`：`MalodyOsuCounter` 纯 Rust 移植（osu!mania V1 窗口、无 LN 模式重算、支持 `Flip/Const/Death/Slow/Dash/Rush` 且加减速不缩放窗口、末尾提前结束自动结算）
  - `src/report.rs`：按 `(hash, 谱面后缀)` 合并最佳成绩与 CSV 导出
  - `src/main.rs`：命令行入口
- `gui/`（`mania-rating-analyze-gui`）：基于 `gpui-kit v0.11.0` 的桌面 GUI 应用

## 统计与筛选规则

- **合并去重口径**：按 `(hash, chart_ext)`（谱面内容 MD5 + `.osu` 或 `.mc` 后缀）跨账号、跨来源、跨 Mod 合并，取 **Rating 最高** 的一条记录（因此 osu! 与 Malody V 游玩同一份 `.osu` 文件会自动合并取最佳）。
- **osu! stable 规则**：
  - 仅处理原生 mania 6K，排除 `Random`、`Easy` 与零判定记录；不同速率/HR 分别计算难度；
  - 筛选规则：保留 `rating_acc >= 96%` 且 `lns / (notes + lns) <= 25%`（排除总物量为零）。
- **Malody V 规则**：
  - 从 `.mrv` 回放原始按键时间戳重新计算 osu! 六类判定（不依赖原 Malody 判定）；`.mc` 谱面经 `mania-converter`（`v0.6.1`）在内存中转为 `OsuDataLegacy` 计算定数；
  - **全部以无 LN 模式评估**：所有 LN 物件均转换为相同起始时间的普通 Note 来计算难度与 osu! 判定，不再按 LN 占比过滤；筛选规则为 `rating_acc >= 96%`。
- **`delta` 与 `Top10 mean`**：
  - `delta = rating - level`（`level` 为该次游玩 Mod 对应等级）；
  - 按 `floor(level)` 分组统计 `[0.0, 0.5)` 至 `[4.5, 5.0)` 共 10 个区间的成绩数量（列标题显示区间下界 `0`、`0.5`、`1`、`1.5`、`2`、`2.5`、`3`、`3.5`、`4`、`4.5`）；
  - **`Top10 mean`**：取该等级区间内所有 `delta > 0` 的成绩中最高的 10 个求平均值；若 `delta > 0` 的成绩不足 10 个则记为 `N/A` 且不参与最高等级评选；
  - **最高等级**：输出所有 `Top10 mean >= +2.5` 的等级中最高的 `Level floor`，若没有符合条件的等级则显示 `0`。

## 运行桌面 GUI

```powershell
cargo run --release -p mania-rating-analyze-gui
```

GUI 功能特性：
- **启动自动定位**：Windows 下自动从注册表读取 osu! stable（`.osz` 关联）与 Malody V（Steam AppID `1512940` 注册表及 Steam 库兜底）安装目录；
- **手动选择与校验**：可手动选择目录（osu! 校验 `osu!.db` 和 `scores.db`；Malody V 校验 `replay` 和 `chart` 文件夹），也可清除某一方仅统计单数据源；
- **跨机 JSON 快照**：可将 osu! 或 Malody V 目录的 6K 成绩提取为 JSON 文件，并在另一台电脑上通过“导入 JSON”加载，与读取实际目录完全等价；
- **中/英文实时切换**：右上角按钮一键切换中英文界面；
- **冻结表头分析表**：点击 `Analyze` 后在后台异步统计，下方表格固定首行表头（`Level floor`、`0`～`4.5`、`Top10 mean`）并独立滚动数据行，底部 Label 显示 `Top10 mean >= +2.5` 的最高等级。

## 运行命令行（CLI）

```powershell
# 自动检测 osu! + Malody V 并导出三张表（stats_*.csv、best_*.csv、best_stats_*.csv）
cargo run --release

# 仅统计单数据源 / 不筛选
cargo run --release -- --malody-only --no-filter --out .\output

# 导出 JSON 快照
cargo run --release -- --export-osu-json osu_6k.json --export-malody-json malody_6k.json

# 使用 JSON 快照合并统计（支持目录与 JSON 任意混用，或只给一个数据源）
cargo run --release -- --osu-json osu_6k.json --malody-dir "D:\SteamLibrary\steamapps\common\MalodyV"
```

## 测试

```powershell
cargo test --workspace
```
