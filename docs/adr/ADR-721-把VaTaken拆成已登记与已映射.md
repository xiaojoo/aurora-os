# ADR-721: **把 `VaTaken` 拆成「已登记」与「已映射」** —— 第一跑就点出了 13 跑的真因

状态：**已采纳**（2026-12-10；`check 55/55`、默认档 ktests 108/107、`t_va_denied_reasons` 绿）
关联：**ADR-718（两因合一，只能靠 warn 反推）**、ADR-715/716（那两片靠 warn 行做的推断）、
ADR-044（环内边棘轮）、ADR-688（台账用例的差分）、ADR-720（同一轮的负样本修正）。

> 写作纪律：每条结论标【实测】。

## 1 **动机**

ADR-718 §5 记着：`reserve_va_at` 把「已登记」与「已映射」合成**一个 `bool`**，
`LoadError::VaTaken { va }` 也只带地址，所以串口只能说「目标 VA 已被登记或已映射」。
ADR-715/716 只能靠 `va: 保留 … 仍已映射` 那串 warn 反推 —— 而 ADR-718 已证明那串 warn
**本身是多块 drop 的正常形状**，反推的地基是浮沙。

## 2 **落地**

| 层 | 改动 |
|---|---|
| `mm` | 新增 `VaDenied { Reserved{va,res_base,res_end}, Mapped{va}, Invalid, NotReady, Full }` 与 `reserve_va_at_checked()`；`reserve_va_at()` 保留为一行包装（既有调用方一个字不改） |
| `mm` | `reserved_end()` 重构成 `reserved_range() -> Option<(base,end)>`，旧名保留为包装（两处扫描逻辑只剩一份） |
| `sched` | `LoadError::VaTaken` 拆成 `VaReserved{va,res_base,res_end}` / `VaMapped{va}` / `VaTaken{va}`（兜底：参数不成立 / 表满 / 未就绪）；短名与 `describe_load` 同步 |
| `sched` | 段登记点改走 `reserve_va_at_checked` 的 `match`；栈窗口那一格的 `is_mapped` ⇒ `VaMapped` |

## 3 **第一跑就把 13 跑的真因说出来了**（本片最重要的一条）【实测】

默认档里那条既有的失败，失败行从

```
elfload: 加载失败 —— 目标 VA 已被登记或已映射
```

变成

```
elfload: 加载失败 —— 目标 VA 落在已登记的保留里（前一个容器还没放手）
```

**⇒ 是 `VaReserved`，不是 `VaMapped`。**

### 3.1 **顺手纠正 ADR-718 §1 的一处推理**

ADR-718 §1 写：「第二块（`0x100004000`）drop 时**没有 warn** ⇒ 那一次 `release_va` 成功了」。

**"没有 warn"只证明"没有被拒绝"，不证明"真的发生过一次 drop"。**
新读数把这件事钉死：**保留仍在** ⇒ auicalc 段 1 的第二块 `Mapping`
**根本没有 drop**（持有它的 `Loaded` / `OwnedSet` 没被回收），而不是"drop 了却没放掉"。

| 项 | ADR-718 的写法 | 现在的读数 |
|---|---|---|
| 第 4 页有 Mapping 覆盖 | ✅ 对（贪心 4+2） | 不变 |
| 那次放手成功了 | ❌ **错**（把"没拒绝"当成了"发生了"） | **保留仍在，第二块从未 drop** |

**所以根因从"回收路径拒绝"再收窄一步：问题在"谁持有第二个 `Mapping` 而不放手"。**
**本片没有去修它**（那是下一片）。

## 4 **新用例与变异证红**【实测】

`t_va_denied_reasons`（`ktests/memory/mm.rs`）三格：

| 格 | 做法 | 期望 |
|---|---|---|
| ① Reserved | `alloc_va_range(2)` 占一段，再在同一基址要一次 | `Reserved`，且 `res_base == v.0`、`res_end == v.0 + 2 页` |
| ② Invalid | 未对齐基址（`v.0 + 1`） | `Invalid` |
| ③ 不是"永远拒绝" | 放掉之后再要同一基址 | 成功（之后再放掉） |

读数：`va-denied: Reserved=true Invalid=true 放掉=true 再要=true ⇒ true`；
**ktests 总数 107 → 108**，唯一红格仍是 `t_elf_load_run`（就是 §3 那条）。

**变异证红**：把 `reserve_va_at_checked` 的 `Reserved` 误报成 `Mapped` ⇒
`va-denied: Reserved=false …` ⇒ **`t_va_denied_reasons -> failed`**；
按字节还原（sha 核对）后回 `Reserved=true … ⇒ true`。

**`Mapped` 没有构造样本**（诚实边界）：`map()` 直铺不登记保留，而 `release_va` 在页还映射时拒绝
⇒ "已映射且无保留"只能由分配器错误或绕过 `reserve_va_at` 的直铺制造。本片不为它编一个假样本。

## 5 **接口登记与棘轮：一次 +2 的显式增长**【实测】

`check-module-interfaces` 当场抓了两条（这正是它该做的）：

```
public_api 漏登记：mm::VaDenied（被 sched/user 在产品路径上引用）
public_api 漏登记：mm::reserve_va_at_checked（被 sched/user 在产品路径上引用）
环内边 sched->memory 站点数 261 > 登记 259（ADR-044 棘轮：环内引用只许减不许增）
```

处理：

1. `docs/architecture/module-interfaces.toml` 的 `public_api` 补两条；
2. **棘轮 259 → 261**，并在 TOML 里写明为什么：原因类型只有让 `sched` 命名它才传得出去，
   而**没有删掉任何既有站点**。ADR-044 的棘轮要求逐条相等，所以这是一次**登记过的增长**，
   不是"上界"（ADR-044 §51 明确拒绝过只登记上界）。
3. `check-interface-change` 要求"接口变更先有决策、后有实现" ⇒ 本 ADR 与实现同批。

## 6 **读数**

```
check：55/55（写本 ADR 之前那一刻少一道，因 check-interface-change 要求 ADR 同批）
默认档：ktests 108/107，唯一红格 t_elf_load_run（失败行已指名 VaReserved）
t_va_denied_reasons：Reserved=true Invalid=true 放掉=true 再要=true ⇒ true
变异（Reserved→Mapped）：Reserved=false ⇒ 用例红；还原后复绿（sha 核对一致）
```

## 7 **诚实边界**

| 项 | 状态 |
|---|---|
| 「已登记 vs 已映射」分开了 | ✅ **已实测**（失败行指名 `VaReserved`） |
| 新用例三格 + 变异证红 | ✅ **已实测** |
| `Mapped` 的负样本 | ❌ **没有**（不可通过公开 API 构造，理由见 §4） |
| auicalc 的第二个 `Mapping` 为什么不放手 | ❌ **未查**（本片只把问题指到了它） |
| 整链未重跑 | ❌ 137 行里那些 `VaTaken` 族的红格应各自报出新名字，但**新基线没建** |
| 真机 | ❌ 0/51 |

## 8 **下一步**

| # | 做法 | 为什么 |
|---|---|---|
| 1 | **查 auicalc 段 1 第二块 `Mapping` 的持有者**：`load()` 的 `owned` → `spawn_user` → 任务退出 → 回收者 这条链上谁没 drop | §3.1 已把问题指到"持有"这一侧 |
| 2 | 让 `t_elf_load_run` 用与 auicalc 不重叠的 VA（或装载前断言保留数前后差） | ADR-718 §4 的"绿红由链接顺序决定"要收口 |
| 3 | 整链重跑建立新基线 | 本轮接口与诊断都变了 |

## 9 **一个方法论**

**给判据装一台"会说话的仪器"，比替它猜原因便宜得多。**
本片只加了两个枚举变体与一条用例，就把 ADR-715/716 靠 warn 行猜了三天的东西一次读了出来 ——
**并且反过来证明那三天里有一句推理是错的**（"没 warn ⇒ 成功了"）。

## 10 未决

1. **auicalc 的 `Mapping` 持有者**未查（§7）。
2. **`Mapped` 无负样本**。
3. **整链未重跑**（新基线未建）。
4. **13 个 HANG 跑**未归因（ADR-718 §6）。
5. **CI 的 miri 撞 6 小时上限**（BACKLOG §CI 补记），未改 workflow。
6. **真机 0/51**、**§4.9 / §9.1 / §9.2 本机不可完成**（ADR-647）。
7. **帧时钟未实现**；**W1–W14 抖动未定位**；**真屏未人眼验证**；**字库仅 10 键、无障碍树不存在**。
