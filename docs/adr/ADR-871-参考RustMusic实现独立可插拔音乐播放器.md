# ADR-871：参考 RustMusic Desktop 实现独立可插拔音乐播放器 `aui-music`

状态：已采纳（2026-12-27，用户要求「参考这个项目实现一个音乐播放器；https://github.com/larevuegeek/rustmusic-desktop.git 按这个优先级进行」）
- 范围：新增独立 crate `crates/aui-music`（no_std、零堆、零 `unsafe`，只依赖 `aui-core`）；`crates/aui-desktop` 默认开启 `music` feature 接入（`App::Music`、启动器 tile 9、默认窗 1200×660、最小 760×560、点击/悬停/滚轮/键盘/UI 键/tick/绘制适配器）；新增 `tests_music.rs`；基线/门禁/SBOM/CI 登记；r30 live ISO/QEMU 实拍。无新 syscall、无新 `unsafe`、不改内核调度/内存/中断语义。
- 边界：本轮是**会话内模拟播放状态**的音乐播放器（曲库/队列/进度/音量/喜欢/最近/歌词/歌单/音频设置都在内存中推进，设置页明确标注「会话内模拟 · 未接声卡」）；**不发声、不落盘、不读真实音频文件**，封面为程序化绘制。插拔是编译期独立文件夹 + `music` feature，不是运行期热插拔或应用商店安装/卸载。

## 背景

- 参考仓库：`https://github.com/larevuegeek/rustmusic-desktop.git`（只读浅克隆 `H:\aurora-os\.scratch\music-ref`，参考界面截图 `H:\aurora-os\.scratch\music-ref-png\`）。
- 按用户给定优先级落地：**Audio → Library → Tags/covers/lyrics → Playlists → Network/system**。其中 Audio 的「播放状态机/输出设备与直通选项/音频设置页」已实现为会话内模拟；Library（曲目/专辑/艺人/流派/文件夹/搜索/歌单/混音卡）与 Tags/covers/lyrics（曲目元数据、程序化封面、同步歌词与浮层）已实现；Playlists（收藏/最近/夜间驾驶/专注写码/最常播放/固定歌单）已实现；Network/system（网络、系统媒体键、MPRIS、真实声卡与文件系统）未做。
- 全仓当前没有内核声卡与音频子系统，因此本轮不伪造「已能放音」：播放进度只在内存中推进，`FLAC 24 bit · 96 kHz`、`USB DAC · 位完美`、DSD DoP、独占模式等都是界面与状态机语义，不是真实硬件读回。

## 决策

### 1. 独立 crate `crates/aui-music`

- `Cargo.toml` 仅依赖 `aui-core`，workspace lints；`lib.rs` 顶部 `#![cfg_attr(not(test), no_std)]`、`#![forbid(unsafe_code)]`、`#![allow(missing_docs)]`；目录 `crates/aui-music` 可整体删除。`cargo build -p aui-music --target x86_64-unknown-none --offline` 成功。
- 模型（`lib.rs`）：固定容量状态机，常量 `TRACK_COUNT=20`、`ALBUM_COUNT=11`、`ARTIST_COUNT=7`、`GENRE_COUNT=7`、`FOLDER_COUNT=4`、`PLAYLIST_COUNT=6`、`MIX_COUNT=4`、`QUEUE_CAP=20`、`HISTORY_CAP=12`、`SEARCH_CAP=32`、`RECENT_CAP=12`、`LYRICS_CAP=10`、`LYRICS_SETS=4`、`QUALITY_COUNT=4`、`DAC_COUNT=4`；页面枚举 `Page`（Home/Tracks/Albums/AlbumDetail/Artists/ArtistDetail/Genres/GenreDetail/Folders/FolderDetail/Playlists/PlaylistDetail/Liked/Recent/Queue/Search/Settings）、导航 `Nav`、循环模式 `RepeatMode::{Off,All,One}`。
- 状态与动作：已实现「播放/暂停、曲目点击播放、列表/歌单/专辑/艺人播放全部、随机播放、上一首/下一首、队列跳转、随机下一首不重复、末尾回绕/暂停、单曲循环、`prev` 超过 3 秒回当前开头否则切上一首、`tick` 自然播完切歌/回绕、进度 seek 与 `seek_by` 夹取、音量夹取、喜欢、最近播放、播放次数、固定歌单与智能歌单（收藏/最近/最常播放/夜间驾驶/专注写码）、搜索（曲目/专辑/艺人，大小写不敏感，输入/Esc 清空/失焦）、同步歌词索引与歌词浮层切换、音频设置（4 输出设备、独占模式、DSD over PCM、4 档解码质量、设备测试 `dac_test`）、返回栈与页面滚动」；均只操作固定数组，无堆分配。
- 公开查询/交互入口：`page/scroll/search_text/search_focused/back_enabled/queue/queue_pos/current/is_playing/pos_ms/duration_ms/volume/shuffle/repeat/lyrics_open/hires_only/dac_device/exclusive/dsd_dop/quality/dac_test/is_liked/plays/recent`；静态目录 `track/album/artist_name/genre_name/playlist/album_tracks/artist_albums/artist_tracks/genre_tracks/genre_albums/folder_tracks/hires_album_ids/playlist_tracks/mix_tracks/search_tracks/search_albums/search_artists/page_title/up_next/current_lyrics/lyrics_index`；`click/hover_rect/control_rect/wheel/on_key/begin_search/commit_search/escape/nav/goto/back/set_scroll/scroll_by/wheel` 统一交互入口。
- UI（`ui.rs` ~114 KB + `ui/input.rs` ~32 KB）：`MusicDraw` trait 解耦像素后端；深绿黑 RustMusic 主题 `Palette`；29 个自绘 `MusicIcon`；几何布局 `home_layout/album_grid/album_detail_layout/artist_detail_layout/playlist_detail_layout/search_layout/settings_layout/view_rect`；绘制顶栏（返回/搜索/头像/设置齿轮）、侧栏（首页/曲目/专辑/艺人/流派/文件夹快捷格、音乐资料库、6 个歌单、固定专辑、Alex 资料卡）、首页（问候语、正在播放 Hero、接下来播放/最近播放面板、4 张为你推荐卡）、专辑网格（含「仅 24-bit」筛选）、专辑/艺人/歌单详情、流派/文件夹/曲目/收藏/最近/队列/搜索结果列表、底部播放栏（封面/标题/进度/播放控制/喜欢/歌词/队列/音量/格式角标）、歌词浮层（当前行高亮 + 关闭）、音频设置页（模拟徽标、资料库卡、4 输出设备卡、独占/DSD 开关、解码质量分段、设备测试按钮/结果卡、滚动、页脚）；封面按调色板/条纹/三角/圆点/波浪图案程序化绘制，不读真实图片。
- 布局细节（按参考截图与宿主实拍反复校对）：主区左右留白 `MAIN_PAD=32`；首页 Hero 184px 高、右侧面板 204px、推荐卡四列；专辑格 232×156 起 4 列；播放栏高 96、主播放圆半径 16（中心 `+17`）；设置页 `SET_TOTAL_H=706`（标题 34px + 副标题 `yo+36` + 资料卡 `yo+60` + 设备区 `yo+122/146` 步进 76px + 输出卡 `yo+298/322` + 测试卡 `yo+482/506` + 页脚 `yo+666`）。

### 2. AUI 桌面接入

- `crates/aui-desktop/Cargo.toml`：`default = ["store", "calendar", "qalc", "music"]`，`music = ["dep:aui-music"]`，optional 依赖。
- `lib.rs`：`App::Music = 11`、`APP_COUNT = 12`、`App::ALL/from_index/title("音乐")`；启动器 `launcher_app(9)` 在 feature 开时打开音乐（关时 `None`）；默认窗口 `rect(40, 40, 1200, 660)`、最小 `(760, 560)`；`Desktop` 增 `music: aui_music::Music` 与 `music_tick_ms: u64`；`hover_rect_at` 走 `Music::hover_rect`；`on_wheel` 以 `-delta` 调 `Music::wheel`；`on_key` 处理 Esc 并有 Music 匹配臂；`on_ui_key` 左/右 seek ±5000ms、上/下音量 ±5、PageUp/Down 滚动 ±240；`tick` 在音乐窗口可见时按真实毫秒差 `min(250)` 推进 `Music::tick`，隐藏时把 `music_tick_ms` 清零；`app_click`+`music_app_click` 转发桌面坐标到 `Music::click`，变化时返回脏区。
- `paint.rs`：`paint_window` 增 `App::Music => paint_music`；新增 `MusicCanvas` 实现 `MusicDraw`（fill/fill_round/stroke_round、circle/ring 走桌面 `fill_circle/stroke_circle` + 半透明扫描、triangle/line 自研扫描线 + clip、text 走 `draw_text_clipped_weight`、icon 映射桌面 `Icon` + `icon_custom` 自绘 20 余个图标）；`paint_music` 调 `aui_music::paint(&mut canvas, &d.music, c, Some(d.ptr))`；关闭 feature 时 `paint_music` 退化为纯 `C_BG2` 底色。全部绘制经裁剪与点击区登记回传桌面。
- **缩放文字居中修复（`music_text`）**：桌面 `text_vcenter_y` 只用 16 行字形的 scale=1 墨迹高度；`music_text` 直接套用它，导致 scale=2 的大标题相对行盒下沉约 7px，在专辑/艺人/设置/搜索/专辑详情/歌单详情/首页 Hero 压到下一行副标题或元信息（首版宿主实拍可见「专辑」与「11 张专辑…」重叠）。改为在 `music_text` 内按字重取墨迹包围盒并按 `scale` 放大后居中（`(h - ink_h*scale)/2 - top*scale`），其余 AUI 模块的 `text_vcenter_y` 路径保持不变；同时把标准页头标题行盒扩到 34px、副标题下移到 `hy+36`，并把搜索页/专辑等标准列表 `view_rect` 顶部下移到 `my+66/68`、设置页常量整体 +8，保证标题—副标题—列表/卡片之间有不重叠的间隙。
- feature 组合 `cargo check -p aui-desktop`（默认）、`--no-default-features`、`--no-default-features --features music` 均 EXIT 0；仅既有告警（`aui-text` 4 条、`aui-desktop/src/apps/monitor.rs` 1 条），本轮新增代码零新增告警。

### 3. 测试

- `crates/aui-music` 27 条宿主测试：`default_state_matches_reference_home`、`counts_match_public_constants`、`play_track_play_list_play_all_and_shuffle_play`、`play_pause_tick_and_seek`、`tick_auto_advances_and_respects_repeat_modes`、`next_prev_shuffle_and_queue`、`likes_recent_and_smart_playlists`、`search_keyboard_and_escape_layers`、`navigation_history_and_open_root`、`audio_settings_state_machine`、`tick_advances_lyrics_index`、`paint_home_and_shared_chrome`、`paint_every_page_has_content_and_clickables`、`paint_settings_page_full_details`、`paint_lyrics_overlay_and_empty_lyrics`、`paint_survives_multiple_window_sizes_and_hover`、`hit_at_reports_expected_targets`、`click_topbar_search_and_back`、`click_sidebar_quick_tiles_library_pins_and_playlists`、`click_home_hero_panel_and_mix_cards`、`click_catalog_grids_and_detail_buttons`、`click_standard_list_rows_and_likes`、`click_player_bar_controls`、`click_settings_page_controls`、`click_playlist_detail_rows`、`wheel_scroll_respects_page_max`、`palette_constants_are_opaque_and_distinct`。
- `crates/aui-desktop/src/tests_music.rs` 6 条接入测试：`music_launches_from_launcher_with_rustmusic_window_geometry_and_layout`（tile 9、窗口几何、布局与 `Palette::TOP` 顶栏像素）、`music_play_pause_next_prev_tick_seek_volume_and_toggles`、`music_search_keyboard_lyrics_overlay_and_dirty_repaint`、`music_sidebar_directories_tracks_and_settings_controls`、`music_hover_hand_cursor_and_wheel_scroll`、`music_minimum_window_keeps_player_bar_and_sidebar_legible`；覆盖真实桌面事件路径、脏区重绘逐像素一致性、悬停手形光标、滚轮、最小窗口可读性，并支持 `AURORA_MUSIC_DUMP_DIR` 导出整屏 PPM。`tests.rs` 同步 `APP_COUNT==12`、Music 默认窗几何、启动器 tile 9 的 feature 断言。
- 测试中修掉的问题：`rect` 实参 i32/u16 类型 12 处；播放圆半径 17 溢出 34px 控件矩形导致悬停脏区漏 1px（改半径 16、中心仍 `+17`）；tick 测试先建立时间基线；Esc 搜索需两次（先失焦清空留搜索页，再返回 Home）；悬停空白改测 Next 控件。

## 验证（隔离 worktree `H:\aurora-os-music2`，基线 `7d247e3`）

- `cargo test -p aui-music --offline` → **27 passed / 0 failed**；`cargo test -p aui-desktop --offline` → **214 passed / 0 failed**；`cargo build -p aui-music --target x86_64-unknown-none --offline` 成功；`cargo check -p aui-desktop` 默认 / `--no-default-features` / `--no-default-features --features music` 均 EXIT 0（仅既有告警）。
- 静态门禁：隔离树 `python tools/aurora.py check` → **56/56 ok / 0 fail、EXIT 0**（`build/music2-check.log`）。注意：在隔离 worktree 路径构建出 `auicalc.elf`/`heapprobe.elf` 因绝对路径差 8 字节（1 810 200 vs 1 810 192；874 568 vs 874 560），过 `check-assembly-fresh` 时临时复制本 worktree 产物，跑完已 `git checkout -- kernel/fixtures` 还原、夹具不入提交。
- 基线：`tools/gen_baseline_snapshot.py` 的 `PACKAGES` 加 `aui-music`；`.github/workflows/s1.yml` 宿主测试与 Miri 行加 `-p aui-music`；`docs/BASELINE.md` host_tests 更新为 **1677**、包数 34；`--write/--check` → `tests=1677 fuzz=6 checks=56`。
- SBOM：`docs/release/sbom.json` 重生成（`workspace_packages=51`、`packages=99`，含 `aui-music`，保留既有 kernel/image 摘要字段），`sbom.spdx.json`/`sbom.cdx.json` 由 `tools/sbom_convert.py` 重生成。
- 变异证红（临时改后逐字节还原；首轮三处全部存活，均补强测试后再证红，日志 `build/music-mut-*.log`）：
  - M1 `Music::next` 的循环全部回绕条件 `RepeatMode::All → One`：首轮 27 passed 存活（旧测试只覆盖 `tick` 回绕，没有覆盖 `next()` 在队尾回绕）；补强 `tick_auto_advances_and_respects_repeat_modes` 后 **26 passed / 1 failed**。
  - M2 设置页设备卡步进 `SET_DEV_STEP 76 → 60`：首轮 27 passed 存活（测试点击坐标来自同一布局函数，等价自证）；在 `click_settings_page_controls` 补绝对断言「两行设备卡 y 差 76px」后 **26 passed / 1 failed**。
  - M3 `Music::prev` 的 3 秒阈值 `> 3_000 → > 0`：首轮 27 passed 存活（旧测试在 4s 处只断言位置归零，两条分支结果相同）；补强「位于第 3 首、1s 处按上一首必须切到第 2 首」后 **26 passed / 1 failed**（`next_prev_shuffle_and_queue`）；还原后 27 passed。
- 宿主实拍（1280×800，`H:\aurora-os\.scratch\music-shots\music-{home,albums,lyrics,search,settings,hover}.png`，由 `AURORA_MUSIC_DUMP_DIR` 导出 PPM 后经 `.scratch/ppm2png_music.py` 转 PNG）：标题间距修复后复拍，专辑页、搜索页、设置页、首页 Hero 标题与副标题/元信息不再重叠。

## r30 ISO 实拍（QEMU/OVMF）

- 构建：把主工作区 `.tools/limine-bin` 复制进隔离 worktree 后，`python tools/aurora.py image --features live-iso,desktop-ui` 全流程成功（`build/music2-image.log`）：内核 ELF **54,007,096 B**、sha256 `f33aa30fec7445ca09520e8a728500c29e2eeb6eee5452c47f049fce59661102`；`build/aurora.img` 268,435,456 B、读回 6 条目摘要一致。随后以 `build/iso871-root` 副本与 `.scratch/make_iso_pycdlib_r30.py` 生成 `build/release/Aurora-OS-beta-20261227-music-r30.iso` **57,655,296 B**、sha256 `77fd39e9178c51279599c1ed6d11be07f001b2c451e9575ee412ebe7b4a3ed35`。
- 运行：`.scratch/qmp871_local.py`（q35 / 1G / 1 vCPU / OVMF，QMP 4631、VNC 6001）→ `READY True`，串口 `desktop-ui: ready`，串口 **1239 行**无 PANIC/exception（`build/music2-qemu-871.log`、`H:\aurora-os\build\serial-871.log`）。
- 实拍证据（`.scratch/iso871-*.png`，逐张目检）：
  - `iso871-boot-desktop.png`、`iso871-launcher-music-tile.png`：启动进入桌面；启动台所有应用中第 2 行第 4 项「音乐」图标与标签可见。
  - `iso871-music-home.png`：音乐窗口 1200×660 RustMusic 首页（Alex、20 首曲目 · 11 张专辑、Hero Northern Lights、接下来播放、为你推荐 4 卡、底部播放栏）。
  - `iso871-music-play.png`：点击播放栏主播放键，Hero 按钮由「播放」变为「暂停」、播放栏变暂停图标。
  - `iso871-music-next.png`：点击下一首切到队列第 2 首「Silver Echoes」，最近播放与接下来播放同步变化。
  - `iso871-music-lyrics.png`：点击歌词按钮打开歌词浮层，当前行「Silver echoes in the hallway」高亮。
  - `iso871-music-search.png`：点击顶部搜索框键入 `moon`，搜索结果页显示「“moon” 的搜索结果」与 Paper Moons 曲目行。
  - `iso871-music-settings.png`：点击齿轮进入音频设置页，标题与副标题不重叠，资料库卡、4 输出设备卡、独占模式/DSD over PCM、解码质量「自动」与右上「会话内模拟 · 未接声卡」徽标可见。

## 未验证与边界

- 未接内核声卡/音频子系统：不发声、不解码真实 FLAC/DSD/MP3，不读真实音频文件与真实曲库，不写磁盘（重启回到默认会话状态）；`FLAC`/`Hz`/`DSD DoP`/`USB DAC` 等为界面与状态机语义，不是硬件读数。
- 未复制参考项目全部能力：未做真实音频输出管线、ID3/FLAC 标签读取、真实封面图片加载、拖拽导入、歌单新建/编辑/拖拽排序、均衡器/可视化、MPRIS/系统媒体键、网络流媒体、持久化设置；覆盖的只是本轮优先级下的会话内模型与界面。
- 本轮未跑完整 `aurora.py test` 判定表、Miri、fuzz 与真机；ISO 实拍为 QEMU/OVMF TCG，不是真机；`aurora.py check` 在隔离树 `H:\aurora-os-music2` 实测 56/56（`build/music2-check.log`，含临时同步的 8 字节路径差异夹具、已还原不入提交）。
- AOCI 索引未更新（AOCI MCP 在本会话不可用）。
- 编号说明：并行会话已占用 ADR-869/ADR-870（阶段 C 第一、二片），本轮取 **ADR-871**；基线 `7d247e3` 上重新验证并重建 r30 ISO（早先基于 `8bfed25` 的 r29 已废弃不交付），主工作区并行脏改动不混入。