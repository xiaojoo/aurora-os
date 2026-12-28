# ADR-893：动态链接（PT_INTERP / ld-musl，S2.5）——契约草案与裁决问题清单

状态：已采纳（2026-12-28 使用者逐项裁决 D1–D10 均 A；D5-B 多对象签名清单记 TODO 后补；S2.5a 实施中，补记见文末）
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

## 五、裁决记录（2026-12-28，使用者逐项裁决）

- **D1–D4、D6–D10 均＝A**（推荐项）：Linux 同形分工；扩展 tools/s5 端口管线；PT_INTERP 产物 Linux 初始栈＋最小 auxv；**SYS_ARCH_PRCTL=120**（SET_FS=0x1002/GET_FS=0x1003，PT_TLS variant II，wrfsbase 新 unsafe U1 须登记）；复用钉版供应链；三片 S2.5a/b/c＋特性 dynlink 默认关；PIE 延后（裸 ET_DYN 仍拒）；绑定交给 ld.so；验证按第二台仪器＋变异≥3＋五档零回归。
- **D5＝A，B 记 TODO**：首片 dev 档未签名动态对象按对象计数放行、签名档 fail-closed；**多对象签名清单（interp＋DT_NEEDED 覆盖的 manifest 格式）立 TODO 后补**（BACKLOG 登记），不在 S2.5a/b/c 内。

## 六、实测补记

（分片实施后填写。）

> AI生成
