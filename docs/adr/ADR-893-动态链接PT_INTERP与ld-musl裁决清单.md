# ADR-893：动态链接（PT_INTERP / ld-musl，S2.5）——契约草案与裁决问题清单

状态：已采纳·S2.5a 已验证（2026-12-28 使用者逐项裁决 D1–D10 均 A；S2.5a 实施并验证，补记见文末；S2.5b/c 待做）
关联：ADR-886（exec 签名覆盖闸）、ADR-889（盘根 PID1）、ADR-892（mount 族 110–119 预留）、ADR-130/131（SI 页 argv 与用户态装载器）、ADR-602  BACKLOG（tools/s5 musl 1.2.5 端口管线）、ADR-044（SCC/棘轮）、ADR-298（特性隔离）

## 一、现状事实（代码核实，2026-12-28）

1. **elf.rs 只认 ET_EXEC**：`ET_DYN` 显式拒 `ElfError::RelocationUnsupported`（"本版本没有重定位器"）；**PT_INTERP 完全不解析**；无 PT_TLS、无 PT_DYNAMIC 处理。
2. **无 auxv**：全 kernel/src 与 user/ 搜 `AT_*`/auxv 零命中。exec 的 argv 走 **SI 页 argv 区**（ADR-130），不是 Linux 初始栈（argc/argv/envp/auxv）——musl crt 的 `_start` 期望后者。
3. **无 TLS、无 arch_prctl**：`ARCH_SET_FS`/arch_prctl 零命中；musl 动态链接器 `__init_tls` 必须设 FS 基址。
4. **装载在用户态**：`user/runtime/src/exec.rs`（load→Loaded→spawn/launch：process_create + 段映射 + thread_create(entry, stack_top) + SI 页）；内核 elf.rs 解析 + exec_gate 验签。S2.5 两侧都要动。
5. **musl 端口管线已存在**（BACKLOG §602）：`tools/s5/` 固定 musl 1.2.5 + NDK r26c Clang 17.0.2（`source-manifest.json` 钉版本/URL/SHA-256/许可证），`port_musl.py` 把 Linux syscall tag 翻译到 Aurora int 0x80 ABI（未知 tag 回 -ENOSYS），`build.sh` 目前 **gcc -static 只 builds 静态**；hello_musl/busybox/login 五份夹具已验证。**本机无 musl-gcc/系统 musl**——动态 libc.so/ld-musl 须由该管线新产。
6. **签名闸单载荷**：ADR-886 覆盖闸按单 ELF  payload；interp + DT_NEEDED 多对象不在覆盖内。
7. **mmap/mprotect/munmap（64/65/66）已有**；文件背 mmap 不支持（装载走 read+copy 匿名页，ET_DYN 同法可行，无需文件背 mmap）。

## 二、裁决问题清单（D1–D10）

### D1 总体路线
**问**：动态链接走哪条路？
**选项**：A. **Linux 同形分工**——装载器（内核 elf.rs + rt::exec）解析 PT_INTERP、把主 ELF 与解释器（ld-musl）按 ET_DYN 装到基址、布置 Linux 初始栈 + auxv、跳解释器入口；**重定位全部由用户态 ld.so 做**（内核零重定位器）；B. 内核侧重定位器（内核解 DT_RELA/符号表，跳过 ld.so）；C. 维持静态-only。
**推荐 A**：使用者「主流做法、不留省事后门」标准；B 把 ld.so 的复杂语义（符号版本、TLS、lazy PLT、dlopen）搬进内核，攻击面与复杂度剧增；C 是封闭模型。

### D2 musl 适配路线
**问**：ld.so/libc 的 syscall 怎么接 Aurora？
**选项**：A. **扩展 tools/s5 既有端口管线**——port_musl.py 的 tag 翻译表覆盖动态链接器所需调用（mmap/mprotect/munmap/open/read/close/lseek/fstat/madvise/set_tid_address/set_robust_list/prlimit64/getrandom/exit/exit_group/futex 等），build.sh 增 shared libc.so + ld-musl-x86_64.so.1 + 动态 hello 配方；B. 运行期 Linux 号 personality 兼容层（新机制）；C. 内核重定位（同 D1-B）。
**推荐 A**：仓库已确立并验证的路线（§602），供应链已钉版；B 引入与既有端口并行的第二套 ABI 面，维护双倍。未知 tag 仍 -ENOSYS fail-closed。

### D3 初始栈与 auxv 契约
**问**：PT_INTERP 可执行文件的初始栈怎么布？
**选项**：A. **Linux 初始栈**（rsp→argc, argv[], NULL, envp[], NULL, auxv[], AT_NULL）仅对 PT_INTERP 产物启用；静态 Aurora 产物维持 SI 页 argv 不变；auxv 最小集：AT_PHDR/AT_PHENT/AT_PHNUM（主 ELF 程序头）、AT_ENTRY（主入口）、AT_BASE（解释器基址）、AT_PAGESZ=4096、AT_RANDOM（16B，security::rand）、AT_EXECFN（路径串）、AT_SECURE=0、AT_NULL；B. 全量 auxv（AT_HWCAP/AT_CLKTCK/AT_SYSINFO_EHDR…）。
**推荐 A**：musl ld.so 启动必需项恰好这些；AT_HWCAP 等按需后补。envp 首版空（仅 NULL）。

### D4 TLS 与 arch_prctl（含新号裁决）
**问**：FS 基址怎么设？
**选项**：A. **新 syscall SYS_ARCH_PRCTL=120**（避开 mount 族 110–119 预留），ARCH_SET_FS=0x1002/ARCH_GET_FS=0x1003 子功能；装载器解析 PT_TLS 建初始 TLS 块（x86_64 variant II），ld.so 经 120 设 FS；B. 复用既有线程 syscall 扩展子功能；C. 内核在装载时预设 FS、ld.so 不调 arch_prctl（patch 掉 musl __init_tls 的 arch_prctl）。
**推荐 A**：与 Linux 同形、musl 端口最小改动；新号按 AGENTS.md 须使用者裁决（本清单即裁决入口）。wrfsbase 封装新增 unsafe 须入白名单与 census（U1）。C 偏离 musl 上游语义、端口补丁变脆。

### D5 签名策略
**问**：interp 与 DT_NEEDED 库的验签怎么办？
**选项**：A. **首片 dev 档放行未签名动态对象**（EXEC_UNSIGNED 按对象计数，串口点名）；签名档 fail-closed 拒；多对象签名清单（覆盖 interp+libs 的 manifest 格式）另立子 ADR；B. 本片直接做多对象签名清单（改签名包格式，影响面大）。
**推荐 A**：ADR-886 单载荷格式余量仅 96B，多对象清单是格式级变更，须单独裁决；首片把执行链打通，签名扩展紧随。

### D6 工具链与夹具
**问**：动态产物从哪来？
**选项**：A. **复用 tools/s5 钉版供应链**（musl 1.2.5 + NDK r26c），build.sh 增 shared 配方，产 libc.so/ld-musl/动态 hello 三夹具，verify_elf.py 扩 PT_INTERP/ET_DYN 审计；B. 引入系统 musl-gcc（apt，须批准且偏离钉版供应链）。
**推荐 A**：供应链一致性（SBOM source_packages 已登记）；B 破坏可复现。

### D7 分片
**问**：S2.5 怎么切？
**选项**：A. **三片**：S2.5a＝elf.rs PT_INTERP/ET_DYN 解析 + 装载基址 + 初始栈/auxv + interp 装载（内核+rt，特性 `dynlink`）；S2.5b＝tools/s5 动态管线 + 120 号 TLS + ld.so 所需 tag 全覆盖；S2.5c＝动态 musl hello 端到端 + 宿主仪器 + 变异 + 零回归；B. 一片到底。
**推荐 A**：每片独立过门禁（ADR-298 特性隔离先例）；B 跨内核/用户态/工具链三域，红起来定位成本高。

### D8 PIE（ET_DYN 主程序）
**问**：本片支持 PIE 主程序否？
**选项**：A. **延后**——先 ET_EXEC+PT_INTERP；无 interp 的 ET_DYN 仍拒 RelocationUnsupported（fail-closed 不变）；B. 一并支持。
**推荐 A**：PIE 需主程序自重定位语义与 AT_ENTRY 修正，独立裁决。

### D9 绑定时机
**问**：lazy PLT 还是 BIND_NOW？
**选项**：A. **交给 ld.so**（musl 默认 lazy，DT_BIND_NOW/DF_BIND_NOW 时 now）——内核不感知；B. 强制 BIND_NOW。
**推荐 A**：Linux 同形，零内核决策。

### D10 验证口径
**问**：判据怎么设？
**选项**：A. 动态 hello 经 write 打见证行；ktest 经真实 16 号执行链；宿主第二仪器独立解析夹具 ELF 的 PT_INTERP 路径/ET_DYN/程序头并与 auxv 读数对账；变异≥3（AT_BASE 错→ld.so 崩 EXCEPTION(39) 红；interp 文件缺失→fail-closed 拒启红；无 interp 的 ET_DYN→仍拒红）；零回归默认/fs-open/aurorafs-rw/proc-dev/mount,fs-rw；B. 仅串口见证。
**推荐 A**：第二台仪器纪律（涉及 ELF 装载与签名）。

## 三、推荐裁决下的契约骨架（裁决后细化）

- 特性 `dynlink = ["fs-open"]`（implies handles），默认关；120 号在 dynlink 档实装、其余档 nosys。
- elf.rs：`Program` 增 `interp: Option<[u8; 64]>`、`dyn_base` 装载模式；ET_DYN+PT_INTERP 放行，ET_DYN 无 interp 仍拒。
- rt::exec：Loaded 增 interp 镜像与基址；初始栈页布局 argc/argv/envp/auxv（AT_* 常量两份声明：rt 一份、宿主仪器一份）。
- 120 SYS_ARCH_PRCTL：rdi=子功能（0x1002 SET_FS / 0x1003 GET_FS），rsi=addr/出参 ptr；SET_FS 校验 addr 对齐与 canonical，wrfsbase（新 unsafe U1 登记）；GET_FS copy_to_user。
- tools/s5：port_musl.py tags 扩动态链接器集合；build.sh shared 配方；source-manifest.json 不变（同版 musl）；verify_elf.py 扩审计。
- 签名：dev 档 EXEC_UNSIGNED 按对象计数；签名档遇未覆盖动态对象 fail-closed。

## 四、明确不做（本片）

PIE 主程序（D8）；多对象签名清单（D5 子 ADR）；dlopen/dlsym 运行期装载；符号版本（GNU versioning）完整语义；AT_HWCAP/vDSO；真机/VMware。

**S2.5b 显式任务（S2.5a 实施中发现）**：rt 装载器目前要求段 va 绝对页对齐（`va % PAGE == 0`），真实 musl ld.so 的 PT_LOAD va 是相对非对齐的（如 0x12d0）——S2.5b 须给 rt parse/map 加标准页圆整（map 到 floor(va)，文件内容在首页内偏移 lead=va%PAGE，Seg 增 lead 字段）。S2.5a 合成夹具用 `-Wl,-z,separate-code` 强制段对齐绕过，已验证装载链机制。

## 五、裁决记录（2026-12-28，使用者逐项裁决）

- **D1–D4、D6–D10 均＝A**（推荐项）：Linux 同形分工；扩展 tools/s5 端口管线；PT_INTERP 产物 Linux 初始栈＋最小 auxv；**SYS_ARCH_PRCTL=120**（SET_FS=0x1002/GET_FS=0x1003，PT_TLS variant II，wrfsbase 新 unsafe U1 须登记）；复用钉版供应链；三片 S2.5a/b/c＋特性 dynlink 默认关；PIE 延后（裸 ET_DYN 仍拒）；绑定交给 ld.so；验证按第二台仪器＋变异≥3＋五档零回归。
- **D5＝A，B 记 TODO**：首片 dev 档未签名动态对象按对象计数放行、签名档 fail-closed；**多对象签名清单（interp＋DT_NEEDED 覆盖的 manifest 格式）立 TODO 后补**（BACKLOG 登记），不在 S2.5a/b/c 内。

## 六、实测补记（S2.5a，2026-12-28，WSL2 KVM `/root/adr890-verify`，基线 `a55f3d39`＝ADR-892 分支）

1. **交付**：① 内核 elf.rs：PT_INTERP 提取（≤64B、NUL/可打印校验，BadInterp 新错误码）、ET_DYN+interp 放行、裸 ET_DYN 仍拒（D8）、`has_interp` 供 exec 闸；② exec_gate 签名档遇动态对象 fail-closed（D5，D5-B TODO 在 BACKLOG）；③ process_start 在 SI 页偏移 512 填 AT_RANDOM 16B（security::rand::fill，熵不足 fail-closed）；④ rt elf.rs：ET_DYN 解析 + interp 提取 + `parse_interp`（解释器是裸 ET_DYN，豁免主程序那条拒绝）+ `map_segs_base`；⑤ rt exec.rs：`load_dyn`/`spawn_dyn`/`start_dyn`——主+解释器按基址映射（MAIN_DYN_BASE=+4GiB、INTERP_BASE=+8GiB）、Linux 初始栈（argc/argv/envp/auxv 十字最小集，rsp 16 对齐）、跳解释器入口；⑥ 特性 `dynlink=["fs-open"]`（内核）与 `dynlink`（rt）/`dynprobe-bin`（user/init）默认关；⑦ 合成夹具 `tools/make_dynlink_fixtures.py`（NDK clang `-z separate-code` 编 ET_DYN stub，校验 auxv 四值后 exit(0)，不符 exit(100+i)；Python 手造 MAIN.DYN）；⑧ `user/init/src/bin/dynprobe.rs` 端到端探针 + `tools/verify_dynlink.py` 宿主验证（复用 ADR-885 R1 白名单）；⑨ aurora.py `ensure_dynlink_image`（init=/sbin/dynprobe.elf 触发 mkfs --add 三件预置 + Python 独立校验）。
2. **静态门禁**：`do_check` **56/56**。unsafe 登记：dynprobe U5×2（whitelist [modules] + census 同名段，total 716→718、U5 249→251）；棘轮 sched→memory 265→266（vmo_write）、sched→security 21→22（rand::fill）登记增长；syzkaller 号表重生成（109 条）；subprocess encoding 门禁补齐。
3. **QEMU（KVM）**：dynlink 档 **PASS(33) 212/212**，`t_dynlink_elf` 十格全真（exec_interp/dyn_interp/bare_dyn_rej/exec_plain/bad_fsz/bad_nul/bad_inner/bad_oob/reloc_rej/has_interp）；内核 ELF sha256 `509d5de8c6e751b9c645f987ca97ad3269eda63dbd49db78d39e7aa9265cbfe1`。**端到端**：`verify_dynlink` **PASS**——盘根 dynprobe 装载 MAIN.DYN（ET_DYN+PT_INTERP）→ INTERP.STUB → auxv 四值校验 exit(0) → `dynprobe: DYNLINK-E2E-OK` + PID1 `退出码=Some(0) ok=true`。
4. **变异证红**：M1 rt AT_BASE+0x1000 → stub exit≠0、E2E 见证消失（verify FAIL）；M2 裸 ET_DYN 闸放开 → bare_dyn_rej=false、**FAIL(35)**；M3 interp NUL 位置闸放开 → bad_inner=false、**FAIL(35)**（首轮 HANG 为计时偶发，重跑干净 FAIL）。三者还原后 dynlink **PASS(33) 212/212** + verify_dynlink PASS。
5. **零回归**：默认 118/118、fs-open 211/211、aurorafs-rw 222/222、proc-dev 212/212、mount,fs-rw 221/221 全 **PASS(33)**。
6. **实施中发现**：① 解释器本身是裸 ET_DYN（ld.so 无 PT_INTERP）——parse_interp 豁免，主程序裸 ET_DYN 拒绝不变；② rt parse 要求段 va 绝对页对齐，真实 musl 段 va 相对非对齐——**S2.5b 须加页圆整**（已记 §四），S2.5a 夹具用 `-z separate-code` 对齐；③ RTError 是负 i64，探针打印须取负；④ P2_PID1_OK 是原子布尔不是串口串，见证取 `ok=true` 行。
7. **字节对账**：17 个改动文件 Windows/WSL sha256 完全一致。
8. **未做 / 未验证**：S2.5b（tools/s5 动态管线 + 120 号 SYS_ARCH_PRCTL + TLS + 页圆整 + ld.so tag 全覆盖）、S2.5c（真实 musl 动态 hello 端到端）；多对象签名清单（D5-B TODO）；PIE；完整判定链留合并态重验（890/891/892/893 四片叠加）；Miri/fuzz、真机、VMware 未跑。AOCI：mm.rs 未变动第 10 条未触发，MCP 工具不在本会话工具表。

> AI生成


## 七、S2.5b 实测补记（2026-12-28）

1. 交付：rt 页圆整（Seg.lead，非对齐段 map 到 floor(va)、内容偏移 lead）；SYS_ARCH_PRCTL=120（SET_FS/GET_FS）＋每任务 FS 基址 preempt_point 保存恢复、槽释放清零；合成夹具改全 PIC 内联 stub＋自然非对齐布局（INTERP2 证 lead>0）；tools/s5 port_musl 扩 ld.so tag（ARCH_PRCTL→120、SET_TID_ADDRESS/SET_ROBUST_LIST/PRLIMIT64/MADVISE stub、GETRANDOM/FUTEX/IOCTL→ENOSYS 留 S2.5c）＋build_dyn.sh 构建 shared libc.so/ld-musl（689KB，ET_DYN 审计过）。
2. 验证：check 56/56；dynlink PASS(33) 213/213（t_arch_prctl 往返＋负样本）；verify_dynlink PASS（DYNLINK-E2E-OK＋DYNLINK-NA-OK）；M1 AT_BASE 错/M2 丢 lead/M3 地址闸放开各红，还原复绿；五档零回归全 PASS（proc-dev 一格计时偶发重跑绿）。
3. 棘轮 sched→arch 562→577；SYS 计数 109→110；source-manifest 更新 port_musl/build_dyn（LF 归一哈希）；号表 110 条。
4. S2.5c 待做：动态 hello 链接需 __aurora_start glue（port_musl:196）＋shlib-undefined 处理；真实 musl 动态 hello 端到端；GETRANDOM/FUTEX 接内核能力。

> AI生成


## 八、S2.5c 勘察结论：阻塞于内核 mmap 能力缺口（2026-12-28）

已备：port_musl 动态模式（AURORA_MUSL_DYNAMIC=1 跳过静态专用 crt/pthread/init_tls 补丁，保留上游 FS-based TLS 与 arch_prctl→120）；build_dyn.sh 成功构建 shared libc.so/ld-musl（689KB ET_DYN）并链接 hello_dyn.elf（PIE，PT_INTERP=/lib/ld-musl-x86_64.so.1，DT_NEEDED=libc.so）；muslprobe 探针＋verify_musl_dyn.py＋ensure_musl_dyn_image 卷预置（/hello_dyn.elf /lib/libc.so /lib/ld-musl-x86_64.so.1）。

实测：rt 装载 hello_dyn 成功，ld-musl 开始执行但在用户态重定位/映射时 #PF（err=0x14/0x15 取指不存在/保护错）。根因：**Aurora sys_mmap(64) 不支持 ld.so 必需的三项能力**——① 文件背映射（从 fd 映射 libc.so 段；port_mmap 对 fd!=-1 回 ENOSYS）；② PROT_EXEC（sys_mmap 对 prot bit1 直接 E_DENIED，W^X 拒匿名 X）；③ MAP_FIXED/指定 VA（sys_mmap 只接受 hint=0，非 0 回 E_NOT_SUPPORTED）。静态端口经 rt VMO 映射绕过全部三项；动态 ld.so 须在用户态自映射，缺一不可。

**结论**：S2.5c 端到端阻塞于内核 mmap 扩展，须另立子 ADR 裁决：文件背 mmap ABI（fd/off/flags）、可执行文件映射的 W^X 策略（文件背 X 与匿名 X 区分）、MAP_FIXED/指定 VA、mprotect PROT_EXEC。这是独立的内核能力面，非 glue 可解。muslprobe/verify_musl_dyn/dynamic 端口模式作为 S2.5c 预备基础设施保留（未提交为已完成）。
