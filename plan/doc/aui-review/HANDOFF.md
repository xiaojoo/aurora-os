# B 线 · 正式恢复 2/2（2026-12-31，文本容量与外部回放）

## 1. 当前总目标与验收标准

H:/workspace/docs-agent。B 线 f60e3268-f7f9-4f15-8eaa-35b9146f66a8，父窗 6e8e0b90-ab2c-4c0b-a106-0a8141921aa3。核对 §5 controls 的 6 字节提交边界、拒绝时原文和交互状态、退格重试及外部回放。两次正式恢复均已完成，本线无运行命令。待父窗代跑新增 Rust 用例并集成。

## 2. 已完成改动清单

- aurora-os/crates/aui-host/examples/controls/tests.rs 新增 field_rejection_and_empty_commit_preserve_state，第 11 项。通过点击和 Enter 留存第二行与原确认文本「旧」，按住第一行时对已聚焦字段单次提交「中文!」整段拒绝，随后正好填满、空提交、满额再拒绝、退格重试。逐次核对原文、选择、确认快照、焦点、弹层返回点、抓取及按下状态，最终抬起才切换行。SHA-256 前 16 位 508d99dbec357990。
- aurora-os/docs/ui/application.md 增补文件回放命令、前后文本字段、重复按下过滤和空提交语义，摘要 674143b43d60b635。doc/aui-review/test_verify_controls.py 增加 after=A中B 的部分写入反例，摘要 826ca646f6d2fb88。controls.rs 的 App::key 已在 push_str 前按 UTF-8 字节检查整段，源码摘要 d255ef15b2380a7e。

## 3. 已运行验证与真实结果

- 父窗报告上轮 Rust 10/10。放行重复按下后抓取 Some(2) 对 Some(0)，退出 101，还原复绿。首交缩放向下取整与真实提交入口使用字符数的两次变异均为 0/101/0。
- Windows Python 3.12 UTF-8，项目根 python -X utf8 -B -m unittest discover -s doc/aui-review -p test_verify_controls.py -v 通过 5/5，python -X utf8 -B doc/aui-review/verify_controls.py 通过 3/3。将文档三行写入临时 controls.stdout，调用同一脚本并传入文件，退出 0/1/0。仅把 125% 的 after=A中 改成 after=A中B 即报 scale=125 expected ... after=A中，got ... after=A中B。原文逐字节恢复，摘要 030cfcdbd22a2d17。既有 controls-replay.log 保留首交记录，本次外部回放证据见本段。
- 按新用例六次提交的字面量独立核算 UTF-8，成功、拒绝、成功、成功、拒绝、成功，退格重试得到「中!」，旧确认快照为「旧」。链接、代码围栏、LF、11 个 Rust 测试入口核对通过。离线模型未执行 Rust。

## 4. 未完成事项与下一步第一条指令

1. 父窗同步新版 tests.rs，在 aurora-os 执行 cargo test --offline --locked -p aui-host --example controls，预期 11/11。定向筛选可追加 -- tests::field_rejection_and_empty_commit_preserve_state --exact。
2. 如复核部分写入，仅在隔离副本的超限返回前对空字段追加可容纳的前缀「中文」，定向用例应在拒绝后报实际「中文」、期望空串。还原后重跑该项和全例。外部输出按 application.md 从标准输出文件复核。计划、基线和集成归父窗。

## 5. 关键约束与已排雷结论

本线遵循 Windows 离线限定，全部 Rust、构建、WSL、设备和归档由父窗独占。实际设备及字形排版不在本次回放范围。AOCI MCP 不可用，索引未更新。保留共享树及原行尾，禁扫 build。本线临近会话轮数上限，两次恢复任务已收尾，若另有开发由父窗按根 AGENTS.md 接续。

---

# B 线 · 正式恢复 1/2（2026-12-31，指针与模态输入）

## 1. 当前总目标与验收标准

H:/workspace/docs-agent。B 线 f60e3268-f7f9-4f15-8eaa-35b9146f66a8，父窗 6e8e0b90-ab2c-4c0b-a106-0a8141921aa3。验证按下至抬起只有一个抓取者，切换弹层后旧按键不能穿透，Esc 与 Enter 都恢复原焦点，下一次完整点击可用。父窗告知首交 Rust 8/8、三档输出通过。当前本线无在跑命令，待主窗代跑新版及正式恢复 2/2。

## 2. 已完成改动清单

- aurora-os/crates/aui-host/examples/controls.rs 的 App::pointer 在更新悬停后按 pointer_down 排除重复边沿。按在空白处或切换弹层释放抓取后，物理按键仍可能处于按下状态。重复按下原来会重定向抓取，迟到抬起进而激活错误控件。指针目标仍由 Router 持有，App 只记录单个物理键是否按住。SHA-256 前 16 位 d255ef15b2380a7e。
- aurora-os/crates/aui-host/examples/controls/tests.rs 新增 repeated_press_cannot_retarget_a_held_pointer 和 modal_transitions_quarantine_held_pointer_until_release，共 10 项。覆盖跨控件重复按下、空白开始、鼠标按住时键盘开窗、Enter 与 Esc 关闭、延迟和多余抬起、恢复焦点和再次点击。SHA-256 前 16 位 c4f0268b3c55dd3c。核对 application.md 的同目标成对边沿、焦点恢复和弹层拦截约定与新测试一致。

## 3. 已运行验证与真实结果

Windows Python 3.12 UTF-8 临时离线模型对照 Router::on_button 和 App::pointer 的调用顺序。原版 3054db550e5b98ff 报 AssertionError: ['transfer', 'empty', 'open', 'escape', 'enter']，误激活目标依次为 2、0、4、2、2，退出 1。加入过滤后误激活 0，枚举起始按下、重复按下、抬起各 6 个可选目标及释放抓取与否，6×6×6×2 = 432 组均符合预期。每组另核对孤立抬起及下一次点击。项目根 python -X utf8 -B -m unittest discover -s doc/aui-review -p test_verify_controls.py 通过 5/5。两个 Rust 文件均保持 LF，静态核对 10 个测试入口。模型仅提供离线证据，新增 Rust 用例由主窗验证。

## 4. 未完成事项与下一步第一条指令

1. 主窗同步上述两份 Rust 文件后在 aurora-os 运行 cargo test --offline --locked -p aui-host --example controls 和 cargo run --offline --locked -p aui-host --example controls，预期 10/10 和三个尺度输出。计划、集成记录和共享检查由主窗更新。
2. 独立指针变异可在隔离副本仅将 controls.rs 的 if pressed == self.pointer_down 改为 if !pressed && !self.pointer_down。测试命令追加 -- tests::repeated_press_cannot_retarget_a_held_pointer --exact，应在第二次按下时抓取 left Some(2)、right Some(0)。还原后预期 1/1。缩放取整变异由主窗另跑。
3. 本线待正式恢复 2/2，下一轮宜复核超限拒绝后文本、焦点及确认快照。交接时 used 约 137000，按实际 160000 或 70 轮提前接续，限制输出。

## 5. 关键约束与已排雷结论

本轮只改示例、测试和本线交接。沿用下方约束，父窗独占 WSL、Rust/Cargo、构建与 QEMU，禁扫 build，保留其他在途工作。输入假设为一个逻辑指针按键，Router::pointer_grab() 不能独自表示物理按下状态。AOCI MCP 不可用，索引未更新。

---

# B 线 · §5 控件应用开发与宿主回放（2026-12-31，首交及两次离线复核）

## 1. 当前总目标与验收标准

在 H:/plan 为按钮、两行列表、文本框、弹层提供开发指南与可单独构建、回放、测试的示例。验收以三档缩放、键鼠顺序、容量拒绝、像素和焦点、两次不同故障的证红与复绿为准。B 线 f60e3268-f7f9-4f15-8eaa-35b9146f66a8，父窗 6e8e0b90-ab2c-4c0b-a106-0a8141921aa3。已按后续两次指令在本线复核，待集成方收取。无在跑命令。

## 2. 已完成改动清单

- aurora-os/crates/aui-host/examples/controls.rs 新增 View::new、rect、hit、paint、App::pointer、activate、key、close、draw、replay、main。复用公开布局、路由、四种控件与 TestTarget，按住移出取消，列表共用一个 Tab 停靠点，字段按 6 个 UTF-8 字节整段验收，弹层截获输入、释放抓取并恢复打开前焦点。
- aurora-os/crates/aui-host/examples/controls/tests.rs 新增 8 项，含物理像素、32/33 子项、16/17 对绘制、迟到抬起、无焦点输入与重试。aurora-os/docs/ui/application.md 记录独立命令、预期输出和契约。doc/aui-review/verify_controls.py 从文档或标准输出独立对账，doc/aui-review/test_verify_controls.py 验证三档和 8 种反例。同步 doc/aui-plan.md §5 末段和本文件。

## 3. 已运行验证与真实结果

Windows Python 3.12.10，UTF-8，项目根运行 python -X utf8 -B doc/aui-review/verify_controls.py 读取文档 3/3，python -X utf8 -B -m unittest discover -s doc/aui-review -p test_verify_controls.py 通过 3/3，缺行、重复、倒序、行坐标、弹层坐标、选择、文字、字节数 8 种反例均被拒。临时合成 stdout 正向、125% y=75、bytes=4、还原四次进程退出码 0/1/1/0。直接运行 tools/aurora.py 的 check_ui_widgets、check_a11y_coverage、check_rect_cmd_pairing 均返回 []。校验示例自动发现配置、直接依赖、文档链接、独立坐标、8 个测试及两处唯一变异点。未执行 Rust，实际结果待父窗。

两轮离线复核追加 before、attempted、after 到示例实际回放输出与样本，明确核对输入前、尝试追加、拒绝后的原文。新增 test_floor_125_then_restore 和 test_character_count_then_restore，最终 5/5。日志 doc/aui-review/controls-replay.log 保留标准错误、退出码及完整 SHA-256。项目根命令为 `python -X utf8 -B -m unittest discover -s doc/aui-review -p test_verify_controls.py -v`，可追加 `-k floor_125` 或 `-k character_count` 单跑。子进程在临时目录运行 `python -X utf8 -B verify_controls.py controls.stdout`。

- 第 1 轮将 125% 的行高向下取整，11 + 2 × 32 = 75，样本报 scale=125 expected row=11,77，got row=11,75，退出 1。还原为 y=77，样本摘要 030cfcdbd22a2d17，退出 0、3/3。
- 第 2 轮仅在隔离的 Python 校验器副本将 len(candidate.encode("utf-8")) 改为 len(candidate)。4 字符、8 字节的 A中B文 被错误接纳，报 expected after=A中B文，got after=A中，退出 1。三档样本的 before、after 均为 A中，完整原文摘要复核一致。逐字节还原校验器至 fa3346893dac90a6，退出 0、3/3。该证据限文档样本和校验器。Rust 文本框原子性仍待集成方实测。

## 4. 未完成事项与下一步第一条指令

1. 父窗从 aurora-os 串行运行 cargo build、cargo run、cargo test，三条后缀均为 --offline --locked -p aui-host --example controls。将 run 的纯 stdout 保存后交 python -X utf8 -B ../doc/aui-review/verify_controls.py <stdout文件>，预期 3/3。示例由 Cargo 自动发现。若按现有示例加入默认测试集，请父窗在共享的 crates/aui-host/Cargo.toml 追加 [[example]]、name = "controls"、test = true 并核定共享基线。
2. 在隔离副本 controls.rs 的 View::new 将 `min: Px(theme.scaled(26)),` 换为 `min: Px(26 * scale_pct / 100),`。精确筛选 `-- tests::scaled_edges_match_pixels_and_hits --exact`，预期 scale=125，(11,76) 实际 Some(2)，期望 Some(1)，第二行上沿 77→75。还原后复跑单项和标准输出。
3. 在隔离副本 controls.rs 的 replay 中将 `assert_eq!(app.text.len(), FIELD_BYTES);` 的 len() 替换为 chars().count()，保留拒绝入口和 before/after 断言。精确筛选 `-- tests::replay_all_scales --exact`，预期 left 4，right 6，原文检查已执行。还原后跑全 8 项和标准输出。父窗独占 Rust 代跑，复核时同步更新了回放字段的最新示例和文档。

## 5. 关键约束与已排雷结论

已核查 ADR-460/462/463/467/473、完整 kernel/src/ktests、已知路径 build/aui-appendix/eeLive3S/{examples,lib}.log 与 build/verify-p2-baseline/release-dI703HTE/packages.log、门禁登记及实现。Theme::scaled(0) 返回 1，确认键固定 64×24，Router 单独抬起可路由到命中项，应用须另查抓取。仅宿主内存与模型，未验字形、设备或实际显示。父窗独占共享基线、Rust、WSL、QEMU、集成、归档和清理。禁扫 build、嵌套派发、提交推送及重启旧工作流。AOCI MCP 不可用，索引未更新。按根 AGENTS.md 每阶段及十次调用内读 used，160K 或 70 轮提前交接。

---

# 主窗集成与归档已完成（2026-12-31）

普通 Live 经设置页切换中文拼音，KVM、virtio-vga、1280×800。正向与还原版 ELF `5ecc689f66ea` 均为 DESKTOP-OK，QEMU 0。16 拍、36 个按键边沿，`shi` 显示 5 格候选，Esc 保留 `note`，再次输入并确认得到 `note是`。撤销、重做后分别确认 `x` 和 `y`，只撤销 `y`。4 对截图双向互换均被拒绝。鼠标重开和关机后项目读盘器、`mtype` 均读到 `note` 和 `note是x`。仅在隔离挂载把桌面原拼音确认从 `commit_text` 改为 `insert_str`，宿主撤销多删了 `x`，Live 在第 16 拍 `undo-y` 光标为 424，预期 431，CONTENT-MISMATCH，CLI 1。 编辑器库 59/59、桌面库 290/290、输入法库 15/15。卷头 CHS 为零，独立读取使用 MTOOLS_SKIP_CHECK=1，前后卷摘要一致。

本机证据位于 `aurora-os/build/gpu-verify/argv-editor-TrUu6kjp/`，可运行 `python3.12 -B verify_archive.py` 复核。 下方分线记录中的待执行步骤已由主窗验收，WSL 临时副本已清理。

---

# B 线 · 普通 Live 编辑器统一文本输入（2026-12-31，离线通过，主窗待实测）

## 1. 当前总目标与验收标准

普通 Live 从 PS/2 和设置页切换布局，经编辑器原有预编辑与选词协议，向正文、查找和替换框一次性提交文本。检查取消、历史、拒绝和修正。以宿主 Rust 正反测试、普通 Live 逐拍、关机读回两份 UTF-8 文本、故意合并历史证红及还原复绿验收。工作树 H:/plan，内层 Git 基础 ecee4d8。B 窗 b37bbdb7-3963-4f24-b616-789139ed732b，父窗 db5c7838-ef1f-4332-867b-f66194b06218 独占 WSL、编译、Rust、设备、QEMU、归档和清理。本线无在跑命令。

## 2. 已完成改动清单

- aurora-os/crates/aui-editor/src/editor.rs 的 Editor::input_text、commit_text、handle_byte、handle_find_byte。把普通键入和确认提交的焦点分派合到同一处，受理结果和重绘请求分开处理。使用原 replace_selection_with、FindState::push_text、KIND_INSERT 与 KIND_OTHER。查找/替换字段超限提示，回删或写入成功后更新提示。
- aurora-os/crates/aui-desktop/src/lib.rs 的 editor_ime_key、cancel_editor_ime、clear_pinyin_limit。已有预编辑拒绝第 17 个字母，现在提示拼音已满，退格或各取消入口清理该提示。沿用 Ime::commit_with、原拼音确认、候选鼠标命中、Esc、失焦和快捷键路由。普通 Live 的 desktop_ui_loop → Desktop::on_key 已接通，设置下拉 DD_INPUT_KB 选项 1 已能启用拼音。无需额外内核输入协议。
- aurora-os/crates/aui-editor/src/tests.rs 新增 3 项 text_input_，aurora-os/crates/aui-desktop/src/tests_editor_ime.rs 新增 4 项。覆盖真实布局入口、字段容量和选词拒绝、重做保护、分页、预编辑上限、单字母确认与连续键入。四份 Rust 文件 SHA256 前 16 位依次为 editor.rs 723953760631baf6、桌面 lib.rs a10ceb72c6541639、tests.rs 28e81c535038dc0d、tests_editor_ime.rs 8a3b9006f246ba65。
- doc/aui-review/save_qemu.py 的 --editor-ime、check_result、first_line，files_tab.py 的 read_edge 可接收另一组 set-2 键码。新增 doc/aui-review/editor_ime.py 的 capture、Observations.check、check_panel、replay、verify 和 test_editor_ime.py 的独立输入模型。新模式与 --files-tab 互斥，仅在普通 Live virtio-vga 隔离副本使用。原有保存与退出判据仍须通过。同步 doc/aui-plan.md §5 和本文件。

## 3. 已运行验证与真实结果

Windows Python 3.12.10 在 H:/plan 执行，依次 9/9、11/11、7/7，旧归档 15 拍及 3 对互换复核通过。新命令行帮助、四个 Python 源文件语法和内层 Git 对三个已跟踪 Rust 文件的 diff --check 通过。另在临时目录模拟 save_qemu.main，16 拍和 36 个键盘边沿、4 对双向互换、两份文件模拟回读及原回调恢复均成功。实读上一轮 editor-saved、editor-unchanged 和 settings 等指定 PPM 核对起始光标 x=410、首行、设置页和保存状态。按 AUIF 码点表和双字重位图检查新增提示与 shi 五个候选均有墨迹。Rust 编译、Rust 测试、新版 Live 和变异未验证。

```powershell
$env:PYTHONUTF8='1'
$env:PYTHONIOENCODING='utf-8'
python -B -m unittest discover -s doc/aui-review -p 'test_editor_ime.py'
python -B -m unittest discover -s doc/aui-review -p 'test_files_tab.py'
python -B -m unittest discover -s doc/aui-review -p 'test_save_qemu.py'
python -B doc/aui-review/files_tab.py aurora-os/build/gpu-verify/tab-g0-CIolrDaV/restored/run-001-gpu/files-tab
```

## 4. 未完成事项与下一步第一条指令

1. 父窗从 Windows 同步上述 4 个 Rust 文件到新隔离副本，核对字节摘要。以下脚本仅供父窗从 wsl.exe --exec 的私有挂载中运行。D 已是本轮新建的 WSL 绝对目录，D/os 是隔离副本，/.cargo 已遮蔽。第 2、3 步沿用同一 shell 和环境。使用全新输出目录，保留完整串口、trace、manifest、ELF 摘要、PPM 和退出码。

```bash
set -euo pipefail
test -n "$D"
cd "$D/os"
test "$(pwd -P)" = "$D/os"
export PYTHONUTF8=1 PYTHONIOENCODING=utf-8 CARGO_NET_OFFLINE=true RUSTUP_TOOLCHAIN=1.99.1
export PATH="$HOME/.rustup/toolchains/1.99.1-x86_64-unknown-linux-gnu/bin:$PATH"
export AURORA_CARGO="$HOME/.rustup/toolchains/1.99.1-x86_64-unknown-linux-gnu/bin/cargo"
export CARGO_TARGET_DIR="$D/os/target"
R="$D/ime-review"
mkdir "$R"
cp /mnt/h/plan/doc/aui-review/{save_qemu,files_tab,editor_ime,test_editor_ime,test_files_tab,test_save_qemu}.py "$R/"
sha256sum crates/aui-editor/src/{editor,tests}.rs crates/aui-desktop/src/{lib,tests_editor_ime}.rs
python3.12 -B -m unittest discover -s "$R" -p 'test_editor_ime.py'
cargo test --offline --locked -p aui-editor -p aui-ime -p aui-desktop --lib 2>&1 | tee "$D/ime-rust.log"
```

2. 正向实测和重放。预期 live-iso,desktop-ui,virtio-gpu、KVM、1280×800、head 0。先按默认布局保存 note，再从 Dock 进设置，点输入与设备、键盘布局、中文拼音，回编辑器。16 拍依次为 base、s、sh、shi、cancel、retry-s、retry-sh、retry-shi、confirm、undo、redo、x、accept-x、y、accept-y、undo-y。预编辑与取消保持 note，shi 有 5 格候选，首格选中。空格后 note是，Ctrl+Z 回 note，Ctrl+Y 回 note是。x、y 各自回车确认，Ctrl+Z 只退 y。回执 36 个边沿，4 对双向互换全部拒绝。要求采集、重放均退出 0，DESKTOP-OK、QEMU 0，重开和关机读盘 NOTE0001.TXT=note、NOTE0002.TXT=note是x（6e 6f 74 65 e6 98 af 78）。

```bash
run_editor_live() {
    export AURORA_BUILD="$D/$1"
    test ! -e "$AURORA_BUILD" || return 2
    python3.12 -Bu "$R/save_qemu.py" --repo "$D/os" --gpu virtio-vga --editor-ime 2>&1 | tee "$D/$1.log"
}
run_editor_live ime-live
python3.12 -B "$R/editor_ime.py" "$AURORA_BUILD/run-001-gpu/editor-ime" | tee "$D/ime-replay.log"
```

3. 只在同一份隔离副本串行变异，故意令正式提交使用普通插入的历史合并。预期前 15 拍仍通过，第 16 拍 undo-y 实际退到 note是，未保留 x，报正文或光标不符，CONTENT-MISMATCH、CLI 1。编译或更早的失败不能作证。退出子 shell 自动还原。再核对原字节，复跑桌面专项和完整分拍。归档请保留 run-001-gpu 下相邻的 editor-*.ppm 和 editor-ime 整个目录，重放同时依赖两处文件。

```bash
src=crates/aui-editor/src/editor.rs
test "$(pwd -P)" = "$D/os"
test ! -e "$D/editor.positive.rs"
cp "$src" "$D/editor.positive.rs"
(
    trap 'cp "$D/editor.positive.rs" "$src"' EXIT
    python3.12 -B - "$src" <<'PY'
from pathlib import Path
import sys
p = Path(sys.argv[1])
b = p.read_bytes()
old = b'self.input_text(s, KIND_OTHER)'
assert b.count(old) == 1
p.write_bytes(b.replace(old, b'self.insert_str(s)'))
PY
    rc=0
    run_editor_live ime-mutant || rc=$?
    test "$rc" = 1
    grep -F 'editor-ime: accept-y body=note是xy' "$D/ime-mutant.log"
    grep -F 'undo-y:' "$D/ime-mutant.log"
    grep -F 'CONTENT-MISMATCH' "$D/ime-mutant.log"
)
cmp "$src" "$D/editor.positive.rs"
cargo test --offline --locked -p aui-desktop --lib tests_editor_ime::
run_editor_live ime-restored
python3.12 -B "$R/editor_ime.py" "$AURORA_BUILD/run-001-gpu/editor-ime" | tee "$D/ime-restored-replay.log"
```

## 5. 关键约束与已排雷结论

ADR-516–519、598 覆盖候选和早期上屏判据，全 ktests 检索命中 diag/auicalc.rs。ADR-814 规定连续键入合并。已知 build/aui-align/kfCOm4xb/desktop.log 和 build/aui-appendix/eeLive3S/lib.log 有既有宿主确认 100 次等记录。旧宿主用例直接改 keyboard_layout，本轮取证从已有设置页切换，无需创建新快捷键。范围为普通 Live 分拍，未验并发按键、真机或 P2。保留原工作树在途改动，桌面 lib.rs、编辑器 editor.rs 与 tests.rs 为 CRLF，桌面 tests_editor_ime.rs、文档与探针为 LF，kernel/src/main.rs 原有 2 个 NUL。禁扫 build、提交推送、完整矩阵、宿主排查、P2 持续写入、VirGL 及重启旧工作流。AOCI MCP 不可用，索引未更新。实际 200K，预计 160000 或 70 轮时由父窗安排未完任务接续。

---

# 主窗集成实测已完成（2026-12-31）

WSL KVM 普通 Live，virtio-vga，最终版和还原版 ELF 8b8da5384ee2 均为 DESKTOP-OK，QEMU 0。15 拍、34 个按键边沿，正反向循环 0→5→0，Ctrl+Tab 保持 1。两次打开右键菜单均在第 1 行拦住导航，Esc 后分别移到 2 和 0。三对截图双向互换均拒绝。鼠标重开和关机后 FAT32 读回 note、notex 一致。仅在隔离副本把 TAB_MODS 写为 0，reverse-wrap 实选 1、预期 5，CONTENT-MISMATCH，CLI 1。

本机取证目录 `aurora-os/build/gpu-verify/tab-g0-CIolrDaV/`。历史 WSL 目录已清理，`history/probes.tar.gz` 按原目录名保存上轮日志、脚本与截图。 以下分线的待验状态和待执行命令均为历史。

---

# B 线 · 普通 Live 文件列表 Tab 分拍取证（2026-12-31，离线测试通过，Live 待验）

## 1. 当前总目标与验收标准

在普通 Live 文件窗口逐拍验证 Tab、Shift+Tab 首尾循环、Ctrl+Tab 保持、右键菜单拦截和 Esc 关闭后的原行恢复。以实际键盘回执、同一输出头的截图、关机退出及 FAT32 回读共同验收。先前六键实测和语义节点宿主测试见 [AUI 计划 §5](../aui-plan.md#5-以辅助功能设置页验证框架可复用性)。

## 2. 已完成改动清单

- `aurora-os/kernel/src/input/kbd.rs` 的 `feed_scancode`、`ui_modifiers`、`TAB_MODS`、`read_char_with_tab_modifiers` 和 `inject_char`。set-1 的 `0x0f` 进入字符分支后，上档转换原样返回 `0x09`。桌面档现在在 Ctrl 转换前识别实体 Tab，把按下时的修饰位和对应字符一起入环。注入字节清零同槽修饰位，旧 `read_char` 调用者仍取字符。
- `aurora-os/kernel/src/main.rs` 的 `desktop_ui_loop` 只在文件窗口聚焦时把带修饰的 Tab 送入 `on_ui_key`。Shift+Tab 为 `0x89 | 0x10 = 0x99`，Ctrl+Tab 为 `0xa9`；普通 Tab 和 Esc 走 `on_key`。保持字符先后顺序，避免 UI 单槽与字符环交错。沿用 `files_nav_key` 和 `files_list_active`。
- `doc/aui-review/save_qemu.py` 的 `--files-tab` 在首轮进入 `/w` 后调用 `files_tab.capture`，收回实际指针位置并继续原有两份文件鼠标重开流程。关机检查后调用 `verify`。新 `doc/aui-review/files_tab.py` 的 `read_edge` 核对单键按下和松开、set-2 扫描码及同一键盘读取，`check_frame` 核对 1280×800 的窗口、卷、六行复选框与菜单，`replay` 重读 PPM 和回执，`verify` 在内存中做三对双向互换。新 `doc/aui-review/test_files_tab.py` 用独立六行模型驱动采集和复核，含错误方向、多选、菜单、延迟穿透、回执、换图、格式、摘要及始终放行的判据反例。
- `doc/aui-plan.md` §5 和本文件同步本线状态。上一轮主窗已完成文件语义 5/5、旧导航 6/6、桌面 286/286，旧证据见 `/var/tmp/aurora-g0-access.uX5M9OOu/`。

## 3. 已运行验证与真实结果

Windows Python 3.12.10，在 `H:/dev/ShopEngine` 执行以下离线测试，分别 11/11 和 7/7 通过。

```powershell
$env:PYTHONIOENCODING='utf-8'
$env:PYTHONUTF8='1'
python -B -m unittest discover -s doc/aui-review -p 'test_files_tab.py'
python -B -m unittest discover -s doc/aui-review -p 'test_save_qemu.py'
```

合成截图交换首末行时命中 `first: 选中 [5]，预期 [0]`，菜单与 Esc 图互换时分别读到 0/740 与 740/740。两条 CLI 的 `--help` 正常。另用临时 Python 模拟对象串接 `save_qemu.main` 和独立回放入口，完成 15 拍、34 次按键边沿、4 次模拟读盘，确认指针归还和原回调恢复。Rust 编译、QEMU、键盘设备和 Live 画面均待主窗实测。

## 4. 未完成事项与下一步第一条指令

1. 主窗先核对上述两个 Rust 文件已进入同一份新隔离副本。以下命令在主窗通过 `wsl.exe --exec` 准备的私有挂载内执行，`D` 已指向新建的绝对路径，`$D/os` 是该副本，当前无编译或 QEMU 并发，已遮蔽 `/.cargo`。先冻结三个 Python 文件。`AURORA_BUILD` 由工具创建，日志放在它外面。

```bash
set -euo pipefail
test -n "$D"
cd "$D/os"
test "$(pwd -P)" = "$D/os"
export PYTHONUTF8=1 PYTHONIOENCODING=utf-8 CARGO_NET_OFFLINE=true RUSTUP_TOOLCHAIN=1.99.1
export PATH="$HOME/.rustup/toolchains/1.99.1-x86_64-unknown-linux-gnu/bin:$PATH"
export AURORA_CARGO="$HOME/.rustup/toolchains/1.99.1-x86_64-unknown-linux-gnu/bin/cargo"
export CARGO_TARGET_DIR="$D/os/target" AURORA_BUILD="$D/live-tab"
test ! -e "$AURORA_BUILD"
mkdir "$D/tab-review"
cp /mnt/h/plan/doc/aui-review/{save_qemu,files_tab,test_files_tab}.py "$D/tab-review/"
python3.12 -Bu "$D/tab-review/save_qemu.py" --repo "$D/os" --gpu virtio-vga --files-tab 2>&1 | tee "$D/tab-capture.log"
python3.12 -B "$D/tab-review/files_tab.py" "$AURORA_BUILD/run-001-gpu/files-tab" 2>&1 | tee "$D/tab-replay.log"
```

2. 预期 `live-iso,desktop-ui,virtio-gpu`、KVM、virtio-vga、head 0，`run-001-gpu/files-tab/` 有 `events.json` 和 15 张 P6 图。零基行依次为 `空 → 0 → 5 → 0 → 1 → 1 → 1 → 1 → 1 → 2 → 1 → 1 → 1 → 1 → 0`。两次右键均在 `(640,244)` 的第 1 行。各自开菜单、被拦截键两拍可见菜单，Esc 后菜单消失且仍选中 1，下一键分别到 2、0。Ctrl+Tab 与两拍被拦截键都双采样，留存第二张。三对互换各方向都应拒绝。保留同跑的串口、trace、原桌面 manifest、构建摘要及退出码。
3. 要求采集和复核两个命令均退出 0，核对 `DESKTOP-OK`、QEMU 0、`NOTE0001.TXT=note` 和 `NOTE0002.TXT=notex` 的关机回读。若失败，按拍名和最后一张 PPM 定位，核对对应设备回执和窗口状态；重试用另一新目录。主窗口统一登记实测结果、根交接、BACKLOG 和证据清单。

## 5. 关键约束与已排雷结论

- 仅主窗运行 Rust、编译、设备、QEMU、集成和 WSL 历史清理。固定离线 Rust 1.99.1，避免 stable 同步。保留在途修改，`main.rs` 有 2 个 NUL，两个 Rust 文件均为 CRLF。禁扫 build、覆盖旧件、提交、推送、重启旧流程、工作流嵌套、系统矩阵、硬件排障、P2 持续写入和 VirGL。本窗 AOCI MCP 不可用，索引未更新。
- 分拍验证使用既有标准保存盘的六行布局，窗口上移 48 px。只验证普通 Live 的可见选择、按键投递和菜单恢复；读屏语义、同拍并发输入及真机待另验。实际 API 200000，按 `get_session({}).context_usage.used` 计数，160000 或 70 轮先交接。
