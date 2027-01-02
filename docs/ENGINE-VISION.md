# Steel Front Engine — 定位与能力分级

> 定稿 2027-01-02。本文写引擎方向与边界；当前实现状态以 `docs/PROGRESS.md` / `docs/ENGINE-PLAN.md` 为准。文中「目标 / 待验证」不是已支持。

## 1. 一句话

Steel Front Engine 是面向 Linux / Windows / macOS 的大世界、高并发、紧凑内存自研游戏引擎。以新图形 API 优先、Rust 为主、AI 原生操控为一等能力；为新技术和运行效率主动放弃旧硬件与广泛平台兼容，不做通用引擎。2D / 2.5D 是附属能力，不是目标。

## 2. 取舍

- **新 API 优先**：主开发路径以 **Vulkan 1.4 / DX12 / Metal** 为目标；兼容回退只保留 **Vulkan 1.2**（按 1.1 级功能基线，最终 feature 清单随能力分级冻结）。
- **硬件地板**：引擎目标最低 GPU = **GTX 900 系 / RX 470 及以上**；更老 GPU 不设路径。具体 feature level 按档实测冻结。
- **大世界 vs 电影感**：全场景保持统一的电影化视觉语言（色彩、镜头、光比、后期风格）；渲染预算分级——
  大世界 gameplay 优先帧率、并发、流式与内存；封闭 / 室内小场景才使用高成本电影级画质预算。当前 PT 是调试 / 烘焙参照，不是 production GI，不承诺全部场景达到 UE 级实时画质。
- **版本**：单主线，不做 UE 式多代并行；API / 资产格式带版本号，升级走迁移。
- **2D / 2.5D**：附属能力，可做；不驱动 RHI / 场景 / AI API 的核心架构。
- **语言**：运行与编辑器核心以 Rust 为主；C/C++、Java（Android 胶水）、Go、SQLite 等仅在明确的平台 / 兼容 / 工具必要性下使用，逐项登记。依赖按引擎阶段白名单准入（登记理由 + 许可证），不引入第三方游戏 / 编辑器框架。旧「不新增第三方依赖」红线属于游戏阶段，已废止。
- **AI 原生**：编辑器、脚本、AI 共用同一操作面与命令面；状态查询、批量执行、事务 / 撤销 / 重放、headless 模拟与截图是一等接口。「人能做 AI 也能做，AI 能做也能撤销」。
- **自定义计算**：游戏侧提供 OpenCL 接口作为目标；实现层级（跨后端 compute 核心 + OpenCL 互操作层）待设计确认，不提前固化为必需依赖。

## 3. 平台 / API / 硬件分级（目标 ≠ 现状）

| 项 | 目标 | 2027-01-02 现状 |
|---|---|---|
| 引擎宿主 | Linux / Windows / macOS（macOS 一等目标） | Windows / Linux 已实测；macOS 未验证 |
| 图形 API | Vulkan 1.4 / DX12 / Metal 主路径；Vulkan 1.2 兼容回退 | 仅 Vulkan 1.3：mesh shader 主路径 + 传统 VF 回退；DX12 / Metal / Vulkan 1.4 未实现 |
| 最低 GPU | GTX 900 系 / RX 470+，走 Vulkan 1.2 回退档 | 目标，尚无这些卡的实机验证；当前游戏口径见 `docs/hardware-requirements-2026-08-11.md` |
| 导出目标 | 开发者选择；只承诺验证过的后端 / 平台 | 现有实现：Windows / Linux、Android 导出；其他是规划或移植，不进入支持承诺 |
| RHI | 隔离 Vulkan / DX12 / Metal 的抽象层 | 未拆分；渲染器当前直接绑定 Vulkan |
| Metal | 一等目标后端 | 规划中；无 macOS 实测设备，未实现 / 未验证；MoltenVK 只作临时路径 |
| 2D / 2.5D | 可选附属层 | 无独立 2D 管线立项；HUD 的 immediate-mode 管线不等于 2D 引擎 |

## 4. 画质分级

- **Performance（大世界 gameplay）**：帧率、并发、流式加载、内存为第一；必须覆盖最低 GPU 回退档。
- **Cinematic（封闭 / 室内小场景）**：高成本电影级画质预算；RT / GI / 高级阴影 / 后处理 / 镜头可按硬件分档启用。
- **Reference（离线 / 对照）**：现有 PT 全景与分屏等属于参照 / 调试，不等同于运行时保证。

## 5. 工程顺序与验证边界

1. **RHI 先拆**：上层 renderer 不依赖 Vulkan 类型；当前 Vulkan 成为第一个后端。
2. **Vulkan 1.4 主路径 + Vulkan 1.2 回退**：先在 Vulkan 内验证最低 GPU 档；DX12 随后（可在 Windows 上验证）。
3. **Metal**：等 macOS 设备或开源贡献者接手；在此之前保持 `planned / unverified`，不得写入「已支持」。
4. **AI API 升级**：在现有 AIPC 上补 schema、事务 / 撤销 / 重放、headless 工具面。
5. **计算接口**：先定跨后端 compute 抽象，再评审 OpenCL 互操作层。
6. **支持矩阵只写验证过的东西**：任何新后端 / 平台 / 最低 GPU 档都必须有实机运行证据后才可宣称支持。

## 6. 当前基础（可复用）

- Vulkan 1.3 渲染器：`VK_EXT_mesh_shader` 主路径、传统 VF 回退、GPU 蒙皮、双阴影、LOD / 剔除、PT 参照 / 分屏（当前调试用途）。
- Windows / Linux 实测、Android 导出实现。
- AIPC：77 条生产命令、编辑器与 AI 共用命令表、遥测；这是 AI 原生的基础，不等于已完成整套 AI 制作 API。
- 依赖：当前直接依赖 10 个，Rust 单语言为主；引擎阶段按白名单扩展平台绑定。
