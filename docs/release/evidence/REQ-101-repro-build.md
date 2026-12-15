# REQ-101 两个独立环境可复现构建对账（2026-12-16）

- **结论**：符合。GitHub Actions run #183（run id `49653366779`，head `488e5c9`）的
  `repro-build` 矩阵两条腿（a/b）分别在两台独立 runner（不同 runner name、全新 VM、
  未使用 rust 缓存）上，从同一源码构建内核与 256 MiB 镜像；`repro-compare`
  核对内核 ELF、镜像、镜像内文件清单三个 SHA-256 全部一致。
- **两条腿的 runner**：
  - A：`GitHub Actions 1000001857` / `Linux-7.0.0-1020-azure-x86_64-with-glibc2.43`
  - B：`GitHub Actions 1000001852` / `Linux-7.0.0-1020-azure-x86_64-with-glibc2.43`
  - `repro-compare` 断言 `runner_name` 不同（两条腿不是同一实例）。
- **三项 SHA-256（A = B）**：
  - `kernel_sha256`（`target/x86_64-unknown-none/debug/aurora-kernel`）：
    `72f14fbea7d69dedadec20245a6f2bec8610878b5c7e54a9abb51cf9eba649d7`
  - `image_sha256`（`build/aurora.img`，268435456 字节）：
    `76e6704cb85f7f2115f3d313a457aa762cd319f5567fa42eb6ff8e8c242618ec`
  - `manifest_sha256`（镜像内 `/EFI/BOOT/BOOTX64.EFI`、`/boot/aurora.bin`、
    `/limine.conf` 排序后摘要表 JSON 的 SHA-256）：
    `71e4ecbecdb353e9f7b2ae1c6ca312d42b127c462aa321172f09e8f08966fd20`
  - 镜像内 `/boot/aurora.bin` 摘要与 `kernel_sha256` 相同；
    `/EFI/BOOT/BOOTX64.EFI` 摘要 `333f7a69379b1f47e019be215885cdc078b9edd6e9255cbe2f706d6c5ec0ef06`
    为 v11.4.1-binary 固定值。
- **环境与命令**：
  - 两条腿均为 `ubuntu-latest`；工具链 `dtolnay/rust-toolchain@1.99.1`（target
    `x86_64-unknown-none` + `llvm-tools`）、Python 3.12；Limine BOOTX64.EFI 版本与
    sha256 在 workflow 中钉死；未启用 `Swatinem/rust-cache`。
  - 构建命令：`python3 tools/aurora.py image`（全新 checkout、空的 `target`/`build`）。
  - 对账命令见 `.github/workflows/s1.yml` 的 `repro-build` / `repro-compare`；
    artifact `repro-compare` 内含本文件原始对账结果。
- **口径**：RELEASE-CHECKLIST REQ-101 原文为「两个独立环境构建同源码，内核/镜像/清单
  SHA-256 一致」，未要求物理机；本条证据以两条不同 runner 实例满足「独立环境」。
- **未覆盖**：跨 OS（Windows vs Linux）字节一致仍不成立（宿主工具链 crate
  disambiguator 写入 `.strtab`，见执行记录 §十六）；本条只对同一 Linux ABI/工具链下
  两条独立 runner 负责。