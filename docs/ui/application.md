# 用 AUI 写一个带确认弹层的表单

[controls 示例](../../crates/aui-host/examples/controls.rs)把一个按钮、两行列表和一个文本框放在同一窗口内。选中第二行，输入文字，再打开弹层确认。应用持有选择、文本、返回焦点和确认结果。宿主通过内存像素、键鼠事件和标准输出回放这次操作。

## 构建与回放

在 `aurora-os` 根目录使用宿主 Rust 工具链。以下命令使用本地依赖缓存，分别构建、执行和运行[示例测试](../../crates/aui-host/examples/controls/tests.rs)。

```sh
cargo build --offline --locked -p aui-host --example controls
cargo run --offline --locked -p aui-host --example controls
cargo test --offline --locked -p aui-host --example controls
```

程序依次回放 100%、125%、150%。每档的断言全部通过才会打印该行。下列三行是预期标准输出，编译器消息走标准错误。坐标按物理像素记录，`row` 和 `ok` 分别为第二行和确认键的左上角，`selected` 从 1 开始。

```text
scale=100 size=200x128 row=9,61 ok=94,64 selected=2 text=A文12 bytes=6 before=A中 attempted=B文 after=A中
scale=125 size=250x160 row=11,77 ok=135,88 selected=2 text=A文12 bytes=6 before=A中 attempted=B文 after=A中
scale=150 size=300x192 row=14,92 ok=178,112 selected=2 text=A文12 bytes=6 before=A中 attempted=B文 after=A中
```

`before`、`attempted` 和 `after` 依次记录超限提交前的原文、尝试追加的整段文字、拒绝后的原文。`text` 与 `bytes` 记录随后退格重试并确认的结果。要从文件独立核对三行，在包含同级 `doc/aui-review` 目录的工作区内，从 `aurora-os` 运行以下命令。文件使用 UTF-8，只收集标准输出。

```sh
cargo run --offline --locked -p aui-host --example controls > controls.stdout
python -X utf8 -B ../doc/aui-review/verify_controls.py controls.stdout
```

校验通过时输出 `controls.stdout 3/3`。省略文件参数时，脚本只检查本文的预期输出。即使最终文字正确，若中间状态显示 `after=A中B`，校验也会失败。

## 从输入到动作

[控件库](../../crates/aui-widgets/src/lib.rs)从矩形和状态生成 `Rendered`。焦点顺序、提交时机和取消策略由示例的 `App` 实现。将宿主按键归一为一次逻辑按下，正式文本单独交给 `Key::Commit`。空格产生的文本只走一次提交。预编辑和按键抬起留给输入适配层处理。

1. 用 `View::hit` 从当前布局取得目标。示例在窗口内使用一个独立的 [Router](../../crates/aui-input/src/lib.rs)，把控件编号当作路由目标。先更新悬停目标，再用 `pointer_down` 过滤单个物理按键的重复消息。首次按下调用 `on_button(hit, true)` 取得抓取。开关弹层会释放抓取，仍须等到物理抬起才能接受下一次按下。
2. 抬起前先读 `pointer_grab()`。调用 `on_button(hit, false)` 后抓取就会释放。只有原抓取者、抬起事件的接收者和当前位置命中者三个编号相同，才调用 `activate`。按在空白处、移出再松开、单独抬起都取消动作。
3. 键盘通过 `on_key().id()` 取焦点。初始焦点在按钮。Tab 按按钮 → 当前选中行 → 文本框 → 按钮循环，Shift+Tab 逆行。弹层打开期间先处理确认与取消，再结束这次分派。
4. 状态变化后以同一份布局生成新帧，先画底层，最后画弹层。回放用 [TestTarget](../../crates/aui-host/src/lib.rs) 对照按下前后、选中与关闭后的实际像素。文字内容从模型和输出核对，框内图标用颜色区分空值与有值。

| 控件和公开函数 | 应用接收的事件顺序 | 执行动作与拒绝条件 |
|---|---|---|
| 按钮 `link_button` | 按下 → 同一按钮内抬起，或聚焦后按 Space / Enter | 释放抓取，保存当前焦点并聚焦确认键。示例传 `stub=false`。占位按钮即使返回矩形也应从命中和 Tab 顺序中移除 |
| 列表 `file_row` | 同行点击，或聚焦后按 ↑ / ↓ | 共用 `activate` 更新单选与焦点。首行向上、末行向下仍选原行。列表整体占一个 Tab 位置 |
| 文本框 `search_box` | 点击或 Tab 聚焦 → 正式提交 → 退格或再次提交 | 接受完整 UTF-8 串。退格用 `String::pop` 删除一个 Unicode 标量。失焦时忽略提交。组合字符的整簇编辑由编辑器提供 |
| 弹层 `confirm_dialog` | 打开 → 仅确认键可命中 → Enter 或确认键点击，或 Esc | 确认时保存选择与文字快照，Esc 丢弃本次确认。两条路径都清除抓取并恢复打开前的焦点。遮罩、Tab、方向键和文本输入都在弹层内截住 |

## 容量与失败处理

| 资源 | 边界与返回值 | 应用处理 |
|---|---|---|
| [列布局](../../crates/aui-core/src/lib.rs) | 每个容器 `MAX_CHILDREN = 32`。第 33 个子项触发 `LayoutError::TooManyChildren`。越界的 `Placement::get` 返回 `None` | `View::new` 传播 `Failure::Layout`，缺少必需矩形返回 `MissingRect`。长列表可按视口分批布局 |
| 每个 `Rendered` | 矩形和命令分别最多 `MAX_CMDS = 16`。恰好填满仍有效，追加被拒后 `overflowed()` 为真，已写入的前缀仍可读取 | `draw` 在执行前拒绝不完整结果并返回 `IncompleteDrawing`。重新分批构建，避免提交只画了一部分的帧 |
| 字段提交 | 示例设 `FIELD_BYTES = 6`，按 UTF-8 字节判断整段能否追加。超限返回 `TextFull` | 输入 `A中` 占 4 字节，再提交 `B文` 整段被拒，保留 `A中` 和焦点。退格剩 `A`，再提交 `文12` 恰好 6 字节 |

文本框有焦点时，`App::key` 先用 `chunk.len()` 与剩余字节数比较，再决定是否调用 `push_str`。测试 `field_rejection_and_empty_commit_preserve_state` 覆盖以下顺序。

1. 空框一次收到 `中文!` 共 7 字节，返回 `Err(Failure::TextFull)`，框内仍为空。即使能放下前缀 `中文`，也要整段拒绝。
2. 提交 `中文` 刚好占满 6 字节。此时 `Key::Commit("")` 成功返回 `Ok(())`，再提交 `!` 则返回 `TextFull`。两次操作都保留原文、焦点、列表选择、指针抓取和上次确认的快照。
3. 退格删除 `文`，重试同一个 `!`，得到 `中!`。按住列表行期间，键盘仍交给文本框，直到在该行抬起才切换选择。

本例每个按钮产生 1 个矩形和 1 条命令，每个列表行 2 个矩形和 1 条命令，文本框 2 个矩形和 2 条命令。打开的弹层依次给出遮罩、面板和确认键 3 个矩形，只有 2 条填充命令。确认键命中取 `rects()[2]` 对应的矩形，绘制按 `cmds()` 顺序执行。关闭后跳过弹层绘制和命中。

## 缩放与相邻边界

`Theme::scaled(v)` 以 32 位无符号整数计算 `(v × scale_pct + 50) / 100`，取整后限制在 1 至 65535。每次从基准值换算。零原点直接取 `Point::default()`，传给 `scaled(0)` 会得到 1。

- 画布基准为 200×128，内边距 9，行高 26，搜索图标边长 12。用 `layout_column` 一次排出四行。125% 时行高 32.5 进为 33，第二个列表项的上沿是 11 + 2 × 33 = 77。此处按每行取整后的高度累加。
- 指针坐标已是目标物理像素。命中采用左闭右开、上闭下开。125% 时在 x = 11 处，y = 76 仍属第一项，y = 77 属第二项，x = 239 已在右侧留白。
- 当前 `confirm_dialog` 根据画布定位面板，确认键固定为 64×24，距面板右边和下边各 8 像素。`file_row` 的图标占位固定为 16×16，`search_box` 图标左偏移固定为 8 像素。控件内部这些物理尺寸沿用公开实现，命中直接复用返回的矩形。

## 复核边界

`replay_all_scales` 运行完整示例。其余用例分别检查拖出与孤立抬起、列表边界和反向焦点、整段拒绝后重试、弹层截获与迟到抬起、物理坐标与像素、控件的矩形和命令数量、布局和绘制容量。宿主示例的 `Key`、`App`、`Failure` 都是本地类型。接入实际窗口时由应用提供逻辑事件和文本，显示提交、字形绘制与设备输入另行验证。
