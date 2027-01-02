# Steel Front Engine · 钢铁前线

> **一套完整的自研 Vulkan 1.3 游戏引擎**，旗舰作品为现代大战场 FPS《钢铁前线 / Steel Front》。
> Rust + ash + winit + glam ｜ **零第三方游戏引擎依赖**（桌面直接依赖 10 个）｜ 当前支持 Windows / Linux / Android；目标平台见定位文档。
> 引擎定位与能力分级（目标 vs 当前实现）见 [`docs/ENGINE-VISION.md`](./docs/ENGINE-VISION.md)。

> **🌐 语言 / Language**：**📖 中文（当前）** ｜ [English ↓](#english)

---

## 这是什么

**Steel Front 已经不止是一个游戏，而是一套完整的游戏引擎（Steel Front Engine）**：《钢铁前线》是构建在这套引擎之上的旗舰示例游戏，
而引擎本身提供渲染器、编辑器、AI 控制面、插件体系、场景/工程系统、资产管线、作业调度、音频与网络后端，以及一整套
「判据先行」的工程验证工具。二者共用同一份代码与同一条构建链——引擎能力不是纸面架构，游戏里的每一个画面、每一条命令、
每一次编辑都在真实使用它。

| 层 | 包含什么 |
|---|---|
| **引擎内核** | 场景图与工程序列化、撤销/重做、资产来源抽象、CPU 拓扑与作业池、SIMD 选路、配置、日志、平台窗口 |
| **渲染器** | `VK_EXT_mesh_shader` 主路径 + 传统管线回退、阴影双图、SSAO、MSAA、地形/道具 LOD、GPU 蒙皮、PT 路径追踪与 PT/光栅分屏、HUD 覆盖层与磨砂玻璃、离屏超分、无头截图 |
| **编辑器** | 场景树（过滤/滚动/键盘导航/多选）、检视面板（变换/材质/数值直填）、资产面板、平移/旋转/缩放 gizmo、撤销重做、工程存取、播放/暂停/单步 |
| **AI 控制面（AIPC）** | TCP 行文本协议：77 条命令、`help` 自省、`plugin.batch` 批量执行、`tel.frame`/`tel.scene`/`tel.pick` 多行遥测；编辑器与 AI 走**同一张命令表** |
| **插件体系** | `EnginePlugin` trait + 注册表、`plugins/<name>/plugin.toml` 数据驱动清单（fail-closed 校验）、导入器扩展点、编辑器行扩展点 |
| **资产管线** | GLB/OBJ 零依赖解析（`byteStride` 严格校验、内嵌 PNG/JPEG 解码、骨骼/动画解析）、图集打包与 UV 重映射、`AssetSource`（Fs/Mem/Android）、Blender 无头管线、程序化城市与道具 |
| **运行时** | 128v128 大战场、三三制连排班指挥、A* 导航/状态机/战术、可破坏障碍与投射物、程序化音频合成、UDP 权威快照联机（S2 握手/会话恢复/压缩快照/预测） |
| **平台** | Windows（Win32/WinMM）、Linux 原生（Wayland/X11/ALSA）、Android（`cdylib` + `android-game-activity` + `AAssetManager` + 触控） |
| **质量体系** | 1200+ 自动化测试、6 道闸门、源码级不变量扫描、注入必红记账（`inject_check` / `judge_audit`）、SPIR-V 哈希清单、CJK 字模守门、提交白名单与密钥门 |

### 设计取向

- **单语言全栈**：从着色器生成、渲染、编辑器到工具链全部 Rust（WGSL 在构建期经 naga 编成 SPIR-V）。
- **零第三方引擎**：不依赖 Unity/Unreal/Godot/egui 等；当前直接依赖 10 个 crate；引擎阶段依赖按白名单准入（见 [docs/ENGINE-VISION.md](./docs/ENGINE-VISION.md)）。
- **引擎与游戏解耦**：`core ← engine ← {editor, game} ← app / aipc`，engine 核心对玩法层依赖硬零（有判据守门）。
- **一切可验证**：每个关键约定要么有会红的测试，要么有源码扫描判据；「声称反向验证」必须真跑注入并记账。
- **平台**：Windows / Linux 已实测；macOS 是一等目标（原生 Metal 待验证）；Android 保留为导出目标；各平台保留真实后端与差异。

---

## 引擎能力总览

### 1. 渲染器（Vulkan 1.3）

- **双管线**：`VK_EXT_mesh_shader`（MESH + FRAGMENT）为主路径；传统 VERTEX/FRAGMENT 管线作为无扩展设备的兼容回退（`RV3D_NO_MESH=1` 可强制对比）。
- **阴影**：静态（每 30 帧）/ 动态（每 2 帧）两张阴影图，3×3 PCF，烘焙 AO 与静态天光。
- **SSAO 与 MSAA**：SSAO 与 MSAA/深度 resolve 门控同源（`RV3D_SSAO=0` 可关）；MSAA 4×。
- **几何与 LOD**：地形三级 LOD + 帧间形态过渡；道具三级 LOD；65536 实例地面场；CPU SIMD 剔除 + GPU 逐实例剔除；道具按街区分桶逐桶绘制。
- **顶点与光照**：44B 顶点（pos/color/uv/normal），法线与 GGX 高光已接；程序化皮肤/立面/地面细节纹理；雨天积水与反射地面。
- **在飞帧安全**：HUD / 地形 morph / 道具等写入路径按在飞帧槽位隔离，上传缓冲「先建新后拆旧」，`acquire` 之后早退统一收敛到 `gpu_stalled`。
- **HUD 覆盖层**：独立管线与顶点缓冲；磨砂玻璃菜单（`RV3D_MENU_GLASS=0` 关闭）；Noto Sans SC 点阵字模。
- **路径追踪（PT）**：`VK_KHR_ray_query` 全景 PT（NEE + 时域累积）；`RV3D_PT_LIVE=1` 启用，`RV3D_PT_SPLIT=<0..1>` 支持 **PT/光栅分屏对比**（左 PT / 右本帧光栅）；`RV3D_PT_SIZE` 控制参照分辨率。
- **GPU 蒙皮**：主/阴影 skin 管线 + 关节矩阵存储缓冲（`@binding(14)`），每在飞帧一份；`RV3D_NO_GPU_SKIN=1` 回退 CPU 路径。
- **离屏与超分**：内部渲染分辨率与设备分辨率解耦（`RV3D_RENDER_SCALE`），升采样 blit；无头模式（`RV3D_HEADLESS=1`）可自动截图（`RV3D_SHOT_AT`）与定时退出（`RV3D_EXIT_AFTER`）。

### 2. 编辑器（`RV3D_EDIT=1`）

- **场景树**：层级实体列表、过滤（`F` / `editor.filter`）、滚动跟随、`↑/↓` 可见行内回绕选中、多选（Ctrl 加选 / `scene.select_many`）。
- **检视面板**：位置 / 朝向 / 缩放（SX/SY/SZ）/ 材质 tint / 自发光；数值直填（X/Y/Z/YAW/SX/SY/SZ）与目标实体绑定，选中变化自动取消；读只读成员会被原子拒绝。
- **Gizmo**：平移 / 旋转 / 缩放（`Tab` 切换），支持多选同量平移与绕组枢轴旋转/缩放；点选与拖拽。
- **资产面板**：`assets/props/*.glb` 列表，PgUp/PgDn 或滚轮翻屏、按子串过滤、点击回写选中；`asset.step` 可驱动实时列表。
- **工程与撤销**：`scene.save` / `load_into`、`project.save` / `project.load`（Ctrl+S / Ctrl+O），TOML 序列化 + `tmp+rename` 原子写；撤销/重做；`Home` 对准选中；复制/粘贴/复制体/删除；`edit-proof` 可证明编辑态帧帧同哈希。
- **播放控制**：`sim.pause` / `sim.step` / `sim.time_scale`；`RV3D_EDIT_PROOF` 自证通道。

### 3. AI 控制面（AIPC，`RV3D_AIPC=<port>`）

- **协议**：TCP 行文本（`HELLO v1`；`CMD <name> [args...]` / `SUB` / `UNSUB` / `QUIT`），单行命令长度上限 16KB。
- **一张命令表**：编辑器按键、`RV3D_PLUGIN_CMD`、AIPC `CMD` 共用 `PluginRegistry` 的同一份命令注册（77 条生产命令）。
- **自省与批量**：`help [prefix]` 单行列出命令用法；`plugin.batch cmd1 ; cmd2` 批量执行并逐步回执。
- **遥测**：`SUB` 后每 250ms 一包多行 `TEL`：`tel.frame`（fps/frame_us/t/mode/sim/scale）、`tel.scene`（entities/sel/primary/undo/world）、可选 `tel.pick`；整包最新值按版本广播给所有客户端。
- **可靠性**：启动期命令等待主线程就绪（有界 10s）；回执超时先标废弃再回 ERR，绝不「报错却执行」；超时半行保留、超长行拒绝并断开；accept 瞬时错误不终止服务。

### 4. 插件体系

- `EnginePlugin { name, register }` + `Registry::install`（重名 panic）；`plugins/<name>/plugin.toml` 声明 `enabled` / `asset_types` / `commands`，零依赖严格解析。
- 已装插件的声明必须真实注册过（拼错/过期 ⇒ 启动 fail-closed，一个插件都不装）；`RV3D_PLUGINS_DIR` 可切换清单目录。
- 扩展点：`add_importer(ext, fn)` → `asset.import` 按扩展名分派；`add_editor_row(fn)` → 检视面板追加行；`add_system` / 编辑行均由引擎真实调用。
- 内置 `debug` 插件清单列全 77 条命令（判据盯同步）；`plugin.list` 自描述含 `importers=[...] editor_rows=[...]`。

### 5. 场景 / 工程 / 资产管线

- **场景**：`Scene` 生成式 `EntityId`（防悬挂句柄）、父子层级、局部/世界变换、tint/emissive、只读镜像（NPC/玩法实体）、`dump_lines` 稳定哈希；编辑器撤销/重做基于场景快照差分。
- **资产来源**：只读 `AssetSource` 抽象——桌面 `FsSource`（路径统一 `/`）、测试/内存 `MemSource`、Android `AAssetManager`；写盘（日志/截图/配置）不走该层。
- **GLB**：零依赖解析器；`byteStride` 敌意值 fail-closed（4 的倍数、≥ 元素大小、accessor 不越界）；支持交错布局、顶点色 `COLOR_0`、内嵌 PNG/JPEG 解码、`skins`/`JOINTS_0`/`WEIGHTS_0`/`animations`。
- **贴图**：道具 albedo 4096² 图集（每格 1024²）、加载期 UV 落格与图集打包；地面细节层 512²；程序化皮肤/立面；`RV3D_PROP_ATLAS_PACKED` 开关。
- **程序化内容**：城市街区/建筑/道具摆放、地形高度场、枪械程序化网格（35 把）；Blender 无头批处理闭环（导入→烘焙→净化→导出→预览）。
- **士兵资产**：`assets/soldier/soldier_rig.glb`（skin=1、7 骨骼、idle/walk/run/aim 四 clip、1.84m）；`RV3D_SOLDIER_GLB` 可换资产。

### 6. 运行时与系统

- **作业与拓扑**：CPU 厂商/型号/拓扑检测（AMD CCX、Intel P/E 核、ARM 1+3+4），`scene_pool` / `ai_pool` 分层亲和绑定；SIMD 选路（AVX-512 / AVX2 / AVX / SSE4.2 / NEON / 标量，逐位一致），`RV3D_FORCE_SIMD` 可锁定路径，`RV3D_DISABLE_AVX512=1` 强制关闭。
- **音频**：纯 std 程序化合成（枪声/爆炸/脚步/环境/音乐），4 路混音 + ADSR/滤波/多声部；Windows `waveOut` FFI、Linux ALSA 原生输出；静默 sink 用于测试/无头。
- **联机**：UDP 服务器权威快照 + 客户端插值/预测；S2 握手（`Challenge`/`JoinProof`/`Welcome`/`Sealed`）、会话 token 恢复（`Resume`）、量化快照（`SnapshotQ/D`）、`SnapAck`/`InputAck` 与输入回滚参照；`rdv` 房间名/打洞中继。
- **AI 与玩法**：128v128 红蓝对抗；波次 / 压力 / 据点三种规则；三三制（营→连→排→班）指挥、火-机动、掩体、包抄；可选 HTTP LLM 指挥官（红蓝各一上下文互搏，失败回退启发式）；6 张 TOML 关卡与 F5 热重载。
- **武器**：35 把现代枪械数据表（弹道、下坠、散射、距离衰减、部位伤害、开火模式、ADS），程序化模型与 CC BY GLB 混用。

### 7. 跨平台

| 平台 | 后端与状态 |
|---|---|
| **Windows 10/11 x86_64** | 主开发/验证平台：Win32 + winmm `waveOut` + 零依赖 Win32 GUI 启动器（更新/快捷方式/壁纸） |
| **Linux 原生（Arch + KDE Wayland）** | Wayland/X11、ALSA、`.desktop` 集成、`SteelFront.sh` 包装、Linux 冒烟门 |
| **Android arm64-v8a** | `cdylib` + `android-game-activity`、`AAssetManager`、触控双虚拟摇杆、sysfs CPU 容量聚类调度、Vulkan 版本动态适配 |

### 8. 工程质量体系

- **六道闸门**：`judge_audit.py`（判据自检：恒真断言/声称无断言/孤儿记账）、`inject_check.py`（按 `tools/injections.txt` 真跑注入，要求测试由绿变红）、`spv_check.py`（SPIR-V 哈希清单）、`cjk_cover_check.py`（源码 CJK 字符必须全部有字模）、`repo_consistency.py`（构建/资产一致性）、`commit_guard.py`（提交白名单 + 密钥扫描）。
- **自动化测试**：`cargo test --release` — 2026-12-29 Windows 实测 **1225 passed + 4 ignored**（另 rdv 1 条）；Linux 侧同期 1230 lib。测试覆盖渲染几何契约、场景/编辑器、AIPC、网络协议、资产解析、AI/玩法不变量、输入、音频等。
- **0 警告红线**：`cargo build --release` 必须 0 警告（`cargo check` 不算，`cargo test` 另跑）；测试编译同样 0 警告。
- **验证工具**：`tools/prod_panic_sweep.py`（生产 unwrap/expect 扫描）、`tools/battle_tally_check.py`（军情守恒）、`tools/audit_vk_resources.py`（Vulkan 句柄释放审计）、`tools/security/netcode_probe.py`、CJK 字模定位 `tools/find_codepoint.py`。
- **审查留档**：`docs/reviews/2026-12-15/` 存有并发/渲染器 unsafe/平台 unsafe/注释规范四份只读审查报告与修复记录；`docs/PROGRESS.md` 记录逐轮红测→修法→判据。

---

## 旗舰游戏：《钢铁前线》

- **背景**：21 世纪架空世界观、2020s 当代东欧/中东战乱城镇；默认武器 **AK-12 风暴 7.62×39mm**。
- **模式**：波次生存、大战场压力（128v128）、据点争夺；红蓝阵营对抗。
- **内容**：35 把现代枪械、6 张 TOML 关卡（`index` / `street_fight` / `open_field` / `factory_ambush` / `bridgehead` / `defense_line`）、可破坏障碍、弹孔与爆炸冲击波、程序化城市。
- **联机**：同机 / 局域网 / 经 `rdv` 中继异地双人；服务器权威、断线重连、会话恢复。
- **演出**：第一人称枪模与动画、ADS 机瞄、HUD 与小地图、磨砂玻璃菜单、PT 参照视图。

---

## 重大里程碑

| 时间 | 里程碑 |
|---|---|
| 2026-08 | Windows 原生 Vulkan 1.3、CPU 亲和与线程池、程序化地表/纹理、阴影与烘焙 AO、`waveOut` 原生音频、联机原型 |
| 2026-08 | 确立 `VK_EXT_mesh_shader` 主路径；外部 GLB 模型管线与程序化枪械；`rdv` 打洞中继 |
| 2026-09 | 路径追踪（ray query + NEE + 时域累积）、Blender 资产化、中文字模换源 Noto Sans SC、阴影/弹孔/道具分桶、全等待上界与卡死降级 |
| 2026-10 | Linux 原生平台与桌面集成、Android 原生移植实装（`AAssetManager`/触控/调度）、离屏渲染缩放与 HUD 覆盖层、联机安全审计与 S2 握手 |
| 2026-11 | 引擎化启动：场景系统、编辑器、AIPC、插件扩展点、工程存取；工程文档与审查报告体系 |
| 2026-12 | 引擎化 60 批收尾：UR-01..19 渲染器审查清零、E4 分层（`crate::game::*` 迁出 + engine 硬零）、编辑器工具化、插件体系 P7、GPU 逐顶点蒙皮、四 clip 士兵替身、PT/光栅分屏、四份独立审查报告与 300+ 注入判据 |

---

## 配置要求

| 场景 | 推荐处理器 | 推荐显卡 | 内存 |
|---|---|---|---|
| **1080P 非光追** | Ryzen 3 3300X ／ Intel 11 代 i3 | RX 6500 XT ／ RTX 3050 6GB | **最低 8 GB** |
| **1080P 光追** | i5-11400F ／ Ryzen 7 3700X | RTX 2070 Super ／ Arc A750 | 推荐 12 GB |
| **2K 非光追** | i5-12490F ／ Ryzen 5 5600X | RTX 3060 Ti ／ RX 6700 XT | 推荐 12 GB |
| **2K 光追** | i7-12700K ／ Ryzen 7 7700X | RTX 5060 ／ RX 9060 XT | 推荐 16 GB |
| **4K 低画质** | i7-13700K ／ Ryzen 9 7900X | RTX 3080 Ti ／ RX 7900 GRE | 推荐 24 GB |
| **4K 高画质** | 270K Plus ／ Ryzen 9 9950X | RTX 4080 Super ／ RX 9070 XT | 推荐 32 GB |

- **CPU 是硬门槛**：128v128 下每帧要推进 256 名士兵的寻路、视线、弹道，外加物理/音频合成/网络；4–6 核会明显掉帧，推荐 8 核以上。
- **显存**：光栅 2 GB 起；PT 参照视图需要额外累积缓冲与加速结构，建议 6 GB 起。
- **内存**：8 GB 可运行（此时不要同时编译）；建议 12 GB 起；12 GB 及以下同一时刻只跑一个 `cargo`。
- **笔记本**：建议独显直连（MUX）；混合输出下 `RV3D_PRESENT_MODE=mailbox` 更稳。

### 图形 API 要求

- **Vulkan 1.3**（必需；实例与设备均按 1.3 创建）。
- **`VK_EXT_mesh_shader`**：主渲染路径；缺失时自动回退传统顶点管线，功能不变、帧率下降。
- **`VK_KHR_acceleration_structure` + `VK_KHR_ray_query`**：仅 PT 参照视图/分屏需要，不影响主流程。
- **`VK_KHR_swapchain`**（必需）；`VK_EXT_debug_utils` 仅验证层/调试时使用。
- 启动日志打印 `gpu-caps:` 与 RT 属性，可确认实际拿到的扩展与限制。

---

## 操作说明

### 游戏内

| 按键 | 功能 |
|---|---|
| W / A / S / D | 移动（`Shift` 冲刺） |
| 鼠标左键 | 射击（玩法态）；非第一人称视图下拖拽旋转视角 |
| 鼠标右键 | 开镜（ADS） |
| Tab | 相机模式循环（第一人称 → 轨道 → 飞行） |
| 1 / 2 / 滚轮 / `/` 命令窗 | 切换武器 |
| B | 切换开火模式（单发 / 三连发 / 连发） |
| R | 进入操控；死亡后复活；游戏中为换弹 |
| G | 投掷手榴弹 |
| N | 补给 / 下一关 |
| Q / E | 升降（飞行/轨道模式） |
| F5 | 关卡 TOML 热重载 |
| Enter | 结算界面重开 |
| ESC | 菜单与设置 |

> **鼠标捕获**：进入玩法后引擎会自行抓取光标；自动化截图/冒烟请使用带 `finally` 强制收尾的封装脚本（`scripts/cap_safe.ps1`、`scripts/pm_play.ps1`），不要裸启动后强杀。

### 编辑器（`RV3D_EDIT=1`）

| 按键 / 命令 | 功能 |
|---|---|
| `Tab` | 切换 gizmo 模式（平移 / 旋转 / 缩放） |
| `↑` / `↓` | 场景树可见行内移动选中（滚动跟随） |
| `F` | 切换场景树过滤（可编辑 / 全部） |
| `Delete` | 删除选中 |
| `Backspace` / `F5` | 撤销 / 重做 |
| `Ctrl+D` / `Ctrl+C` / `Ctrl+V` | 复制体 / 复制 / 粘贴 |
| `Ctrl+S` / `Ctrl+O` | 保存 / 重读工程（记忆路径；`project.save` / `project.load` 可显式给路径） |
| `Home` | 对准选中 |
| `PageUp` / `PageDown` / 滚轮 | 资产面板翻屏 |
| 检视面板数值行 | 直接输入数值（X/Y/Z/YAW/SX/SY/SZ），Enter 提交、Esc 取消 |

---

## 联机说明

### 模式

- **同机双人**：两个进程走 `127.0.0.1`。
- **局域网双人**：加入方填主机的局域网 IP。
- **异地双人**：经 `rdv` 中继做地址发现与打洞。

```powershell
# ── 主机 ──
$env:RV3D_NET = 'server'
$env:RV3D_NET_ADDR = '0.0.0.0:27015'
.\target\release\steel-front.exe

# ── 加入方 ──
$env:RV3D_NET = 'client'
$env:RV3D_NET_ADDR = '主机IP:27015'      # 同机用 127.0.0.1
.\target\release\steel-front.exe
```

异地联机额外需要中继（双方房间名一致）：

```powershell
rdv.exe 0.0.0.0:27020
$env:RV3D_NET_RDV  = '中继地址:27020'
$env:RV3D_NET_NAME = 'myroom'
```

- **服务器权威**：伤害、命中与胜负由主机结算；客户端只做插值/预测。
- **握手与恢复**：S2 挑战应答 + 会话 token；断线后可用 `Resume` 续接（token 失效则回退正常 Join）。
- **快照**：`SnapshotQ`/`SnapshotD` 量化与分片、`SnapAck` 确认、`InputAck` 输入确认；预测回滚仅作参照，不改变本地物理。
- 默认端口 `27015`（游戏）/ `27020`（中继）；发布包附「联机主机」「联机加入」快捷脚本。

---

## 项目结构

```
src/
├── main.rs / lib.rs        # 桌面薄入口 / 引擎主体（事件循环、输入、渲染编排、Android android_main）
├── bin/rdv.rs              # UDP 房间名与打洞中继
├── ui.rs / audio.rs / audio_out.rs / config.rs / net.rs
├── app_*.rs                # 应用层：初始化、事件、窗口、渲染准备、更新、资产（E4 分层）
├── engine/                 # 渲染器、场景、资产、音频/网络基础设施、CPU/SIMD、插件、AIPC 等
│   ├── renderer.rs + renderer/   # 渲染核心 + 22 个子模块（管线/描述符/交换链/阴影/SSAO/PT/录制/…）
│   ├── scene.rs / scene_io.rs / scene_view.rs / undo.rs / editor.rs / asset_browser.rs
│   ├── plugin.rs / aipc.rs / asset_source.rs / asset_texture.rs / asset_*.rs / tex_atlas.rs
│   ├── lighting.rs / procedural.rs / meshgen.rs / gpu_caps.rs / cpu.rs / simd.rs / ray_tracer.rs
│   └── ...
├── game/                   # 玩法层（E4 迁移）：game / ai / ai_command / city / weapons / weapon_data / map / objective
├── engine/guns/            # 35 把枪的程序化建模
├── game/game/              # 会话、玩家、弹道、AI、波次、联机、渲染数据……
plugins/debug/plugin.toml   # 内置插件清单（77 条命令声明）
launcher/                   # 零依赖 Win32 GUI 启动器（版本/更新/快捷方式/壁纸）
android/                    # Android 原生 Gradle 工程
desktop/                    # Linux .desktop 与图标
assets/                     # SPIR-V、地图 TOML、GLB 模型、贴图、字模、PT 着色器
scripts/                    # 构建、冒烟、性能、打包、输入注入、审查工具（PowerShell/Bash/Python）
tools/                      # 审计守卫、Blender 管线、安全探针、rt-bench 等
docs/                       # 工程文档（见下）
```

---

## 本地构建与运行

### 依赖

- **Rust**：稳定版 `rustc` / `cargo`（工具链 1.96.1，edition 2021）；Android 目标需 `cargo-ndk` 与 NDK。
- **直接依赖（桌面 10 个）**：`ash` 0.38、`ash-window` 0.13、`winit` 0.30（`rwh_06` + `android-game-activity`）、`glam` 0.29、`raw-window-handle` 0.6、`log` 0.4、`env_logger` 0.11、`image` 0.25、`naga` 30（WGSL→SPIR-V）、`rspirv` 0.11。
- **系统组件**：Vulkan 加载器（驱动/系统提供）、Windows `winmm` / Linux `libasound`（ALSA）。
- **构建期可选**：`glslangValidator`（重编 PT GLSL 时需要，`scripts/compile_pt.*`）、Blender 5.2（重新生成 GLB 资产时需要，一律无头调用）。
- **依赖准入（引擎阶段）**：核心保持 Rust；平台绑定 / 着色器工具链按白名单加入（登记理由 + 许可证）；不引入第三方游戏 / 编辑器框架。旧「不新增第三方依赖」红线只属于游戏阶段，已废止。Android 的 `android-activity` 传递链为 `winit` 官方入口所需，仅 Android 目标生效。

### Windows

```powershell
git clone https://github.com/Jerry-Hang/steel-front.git
cd steel-front
cargo build --release

# 游戏（工作目录 = 仓库根，或同级带 assets/）
$env:RV3D_AUTOSTART = '1'
.\target\release\steel-front.exe

# 编辑器 / AI 控制面
$env:RV3D_EDIT = '1'; $env:RV3D_AUTOSTART = '1'; $env:RV3D_AIPC = '27133'
.\target\release\steel-front.exe
```

### Linux 原生

```bash
cargo build --release
./SteelFront.sh                 # 包装脚本（Wayland/KWin 环境）
# 详见 docs/linux-native.md
```

### Android

```bash
cargo ndk -t arm64-v8a build --release   # 需 NDK 与 cargo-ndk
```

### 验证与自检

```bash
cargo build --release                     # 0 警告红线（判据只认这个）
cargo test --release                      # 2026-12-29 Windows: 1225 passed + 4 ignored（+rdv 1）
python3 tools/judge_audit.py              # 判据自检（声称反向验证/恒真断言/孤儿记账）
python3 tools/inject_check.py             # 按 tools/injections.txt 真跑注入（应红）
python3 tools/spv_check.py                # SPIR-V 清单一致性
python3 tools/cjk_cover_check.py          # CJK 字模覆盖
python3 tools/repo_consistency.py --self-test
python3 tools/commit_guard.py --scan .    # 提交白名单 + 密钥扫描
```

冒烟（不抢前台、不抓光标）：

```powershell
# Windows：PostMessage 注入 + 无头截图/退出
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run_smoke_pm.ps1
# Linux：
./scripts/smoke_linux.sh
```

无头取证（开发/验证用）：

```powershell
$env:RV3D_GPU='dgpu'; $env:RV3D_HEADLESS='1'; $env:RV3D_HEADLESS_SIZE='640x400'
$env:RV3D_AUTOSTART='1'; $env:RV3D_SHOT_AT='2'; $env:RV3D_EXIT_AFTER='4'
.\target\release\steel-front.exe
```

### 接入外部 3D 资产

```powershell
# 枪械：体检 → 规范化（应用变换/合并单网格/烘顶点色/减面/密集缓冲导出）→ 按武器 key 安装
& "blender.exe" --background --factory-startup --python tools\blender\prep_guns.py -- --in <models_dir>
python tools\install_guns.py

# 世界道具：改生成器 → 重新生成 → 焊接 → 预览（Blender 一律 headless）
& "blender.exe" --background --python tools\blender\build_city_kit.py -- <out_dir>
& "blender.exe" --background --python tools\blender\weld_props.py -- <in.glb> <out.glb>
& "blender.exe" --background --python tools\blender\preview_glb.py -- <in.glb> <out_prefix>
```

### 打包

- **Windows**：`powershell -NoProfile -ExecutionPolicy Bypass -File scripts\package_release.ps1` → `dist\steel-front-<tag>.zip`（exe + `assets/` + 启动脚本 + 启动器）。
- **Linux**：`./SteelFront.sh package`（`scripts/package_release.sh`）。
- 玩家入口：`SteelFront.bat`（Windows）/ `SteelFront.sh`（Linux）。

---

## 文档索引

| 文档 | 用途 |
|---|---|
| [docs/ENGINE-PLAN.md](./docs/ENGINE-PLAN.md) | 引擎化长计划（E1 上报 / E2 渲染器审查收尾 / E3 工具化 / E4 分层收尾）与六道闸门 |
| [docs/PROGRESS.md](./docs/PROGRESS.md) | 逐轮进度与交接记录（红测 → 修法 → 判据 → 实测数字） |
| [docs/pitfalls.md](./docs/pitfalls.md) + `docs/pitfalls/` | 历史事故与陷阱总集（判据失效、静默失败等） |
| [AGENTS.md](./AGENTS.md) | 工程约束（铁律 A–H、未结案清单、教训、验收红线）——面向维护者与 AI 协作者 |
| [docs/linux-native.md](./docs/linux-native.md) | Linux 原生开发/运行/验证环境指南与平台差异 |
| [docs/HANDOFF-mobile.md](./docs/HANDOFF-mobile.md) | Android 移植架构与交接 |
| [docs/HANDOFF-2026-11-25.md](./docs/HANDOFF-2026-11-25.md) | 引擎化交接与当前能力清单 |
| [docs/WEAPON-LICENCE-AUDIT.md](./docs/WEAPON-LICENCE-AUDIT.md) | 枪械模型逐项许可核对与署名块 |
| [THIRD-PARTY-NOTICES.md](./THIRD-PARTY-NOTICES.md) | 第三方依赖与素材来源、CC0 清单、再分发清单 |
| [docs/reviews/2026-12-15/](./docs/reviews/2026-12-15/README.md) | 2026-12-15 独立审查轮报告存档（并发/渲染器 unsafe/平台 unsafe/注释规范） |
| [docs/大战场枪械设计V3.0.txt](./docs/大战场枪械设计V3.0.txt) | 35 把枪的数据表与设计依据 |
| `docs/progress/*.md` / `docs/HANDOFF-*` | 细分主题历史与交接快照 |

---

## 许可证 / Licence

本项目是**一个 AGPL-3.0 内核 + 一份附加许可**，按你的情况三选一（不是「AGPL 上再叠条款」）：

| 轨 | 适用对象 | 适用文件 | 费用 |
|---|---|---|---|
| **1. 开源** | 任何人、任何规模 | [`LICENSE`](./LICENSE)（AGPL-3.0 原文） | **永久免费** |
| **2. 闭源 · 中小** | 组织**季度营收 < 人民币 3000 万元**（年化 1.2 亿） | [`LICENSE-EXCEPTION.md`](./LICENSE-EXCEPTION.md)（AGPL §7 **附加许可**：对合格中小组织豁免 §5(c)/§6/§13） | **免费，无需申请、无需联系** |
| **3. 闭源 · 大型** | 组织**季度营收 ≥ 人民币 3000 万元**（年化 1.2 亿） | [`LICENSE-COMMERCIAL.md`](./LICENSE-COMMERCIAL.md)（另行签署） | **象征性年费** |

- 个人开发者、学生、中小工作室可以直接闭源发布商业作品，无需付费或申请（第 2 轨是**书面、不可撤回**的授权）；
- **季度营收达到或超过 3000 万元：第 2 轨不适用，默认按 AGPL-3.0 履行**（包括 §5(c)/§6/§13），或另行签署第 3 轨商业许可；
- 大型公司更被鼓励走第 1 轨：把引擎侧改动开源比交象征性费用更有价值；第 3 轨是给无法开源团队的出口。

| 文件 | 内容 |
|---|---|
| [`LICENSE`](./LICENSE) | GNU AGPL-3.0 原文（逐字未改） |
| [`LICENSE-EXCEPTION.md`](./LICENSE-EXCEPTION.md) | 中小组织闭源附加许可（营收线、计量口径） |
| [`LICENSE-COMMERCIAL.md`](./LICENSE-COMMERCIAL.md) | 大组织商业许可与联系渠道 |
| [`THIRD-PARTY-NOTICES.md`](./THIRD-PARTY-NOTICES.md) | 依赖与素材逐项来源、CC0 清单、再分发清单 |
| [`NOTICE`](./NOTICE) | 版权归属 + 三轨摘要 + 各路径归属表 |

**再分发前注意**：

1. **中文字模**：来自 **Noto Sans SC（SIL OFL 1.1）** 的裁剪点阵字模，OFL 全文随包（`assets/fonts/OFL-NotoSansCJK.txt`）；唯一义务是保留 OFL 文本与出处。
2. **枪械模型**：仓库只保留 **8 件 CC BY** 模型（含 `ak12.glb`，作者与许可见 GLB `extras`）；再分发须保留 [`docs/WEAPON-LICENCE-AUDIT.md`](./docs/WEAPON-LICENCE-AUDIT.md) §4 署名段（CC BY 要求署名 + 注明修改）。其余武器使用 `engine/guns` 的程序化模型。
3. **CC0 素材**（`assets/props/`、`assets/textures/` 与图集部分）：来自 Quaternius / Poly Haven / ambientCG / OpenGameArt，CC0 1.0，逐件来源见 `THIRD-PARTY-NOTICES.md` §2b。
4. **再分发清单**：`LICENSE`（AGPL 全文）+ `NOTICE` + `THIRD-PARTY-NOTICES.md` + `assets/fonts/OFL-NotoSansCJK.txt` 随包；附直接依赖许可证文本；打包后清点 `assets/guns/` 与 `assets/rt/`。

---

<a id="english"></a>

# Steel Front Engine · English

> **A complete, self-built Vulkan 1.3 game engine** — with *Steel Front*, a large-scale modern battlefield FPS, as its flagship title.
> Rust + ash + winit + glam · **zero third-party game-engine dependencies** (10 direct crates on desktop) · native Windows / Linux / Android.
> Engine positioning and capability tiers (targets vs. current implementation): [`docs/ENGINE-VISION.md`](./docs/ENGINE-VISION.md).

## What this is

Steel Front is no longer just a game: it is **Steel Front Engine**, a full game engine, with *Steel Front* as the game built on it.
The engine ships a renderer, an editor, an AI control plane, a plugin system, a scene/project/asset pipeline, job scheduling,
audio and network backends, and a "spec-first" verification toolchain — all exercised by the game every frame.

| Layer | What it includes |
|---|---|
| **Engine core** | Scene graph + project serialization, undo/redo, asset-source abstraction, CPU topology & job pools, SIMD dispatch, config, logging, platform window |
| **Renderer** | `VK_EXT_mesh_shader` primary path + legacy VF fallback, dual shadow maps, SSAO, MSAA, terrain/prop LOD, GPU skinning, path tracing + PT/raster split view, HUD overlay with frosted glass, off-screen upscaling, headless capture |
| **Editor** | Scene tree (filter/scroll/keyboard/multi-select), inspector (transform/material/numeric editing), asset browser, translate/rotate/scale gizmo, undo/redo, project save/load, play/pause/step |
| **AI control plane (AIPC)** | TCP line protocol: 77 commands, `help` introspection, `plugin.batch`, multi-line `tel.frame`/`tel.scene`/`tel.pick` telemetry; editor and AI share one command table |
| **Plugins** | `EnginePlugin` trait + registry, `plugins/<name>/plugin.toml` manifest (fail-closed validation), importer and editor-row extension points |
| **Assets** | Dependency-free GLB/OBJ parsing (strict `byteStride` validation, embedded PNG/JPEG decoding, skin/animation parsing), atlas packing + UV remapping, `AssetSource` (Fs/Mem/Android), headless Blender pipeline, procedural city/props |
| **Runtime** | 128v128 battles, company/battalion command hierarchy, A* nav / state machines / tactics, destructible obstacles & projectiles, procedural audio synthesis, authoritative UDP multiplayer (S2 handshake, session resume, quantized snapshots, prediction) |
| **Platforms** | Windows (Win32/WinMM), native Linux (Wayland/X11/ALSA), Android (`cdylib` + `android-game-activity` + `AAssetManager` + touch) |
| **Verification** | 1,200+ automated tests, 6 gates, source-level invariants, injection-backed claims (`inject_check` / `judge_audit`), SPIR-V hash manifest, CJK glyph gate, commit whitelist & secret gate |

**Design principles:** single-language Rust end to end (WGSL compiled to SPIR-V at build time); no third-party game engine;
hard layering (`core ← engine ← {editor, game} ← app / aipc`, engine→game references = 0); every convention either has a test
that turns red or a source-scan gate; "reverse verification" claims must be backed by real injection runs; native backends on each platform.

## Flagship game

Alternate-history 2020s, modern Eastern-European / Middle-Eastern war-torn town setting; default weapon **AK-12 Storm 7.62×39mm**.
Modes: wave survival, 128v128 stress battle, objective capture. 35 modern firearms, 6 TOML maps, destructible obstacles, impact decals,
explosions, procedural city, optional HTTP LLM commander, and authoritative multiplayer (LAN or via the `rdv` relay with hole punching).

## Requirements

- **Vulkan 1.3** required; `VK_EXT_mesh_shader` for the primary render path (falls back automatically); `VK_KHR_acceleration_structure` +
  `VK_KHR_ray_query` only for the PT reference view / split comparison.
- CPU is the real bottleneck at 128v128 (8 cores recommended; 4–6 cores drop frames); 8 GB RAM minimum, 12 GB+ recommended;
  2 GB VRAM for raster, 6 GB+ for PT.
- Windows 10/11 x86_64, native Linux (Arch + KDE Wayland tested), or Android arm64-v8a.

## Quick start

```powershell
git clone https://github.com/Jerry-Hang/steel-front.git
cd steel-front
cargo build --release
$env:RV3D_AUTOSTART = '1'; .\target\release\steel-front.exe        # play
$env:RV3D_EDIT = '1'; $env:RV3D_AIPC = '27133'; .\target\release\steel-front.exe   # editor + AI control plane
```

Linux: `./SteelFront.sh` (see `docs/linux-native.md`). Android: `cargo ndk -t arm64-v8a build --release`.

**Verify:** `cargo build --release` (0 warnings, the only accepted check), `cargo test --release`
(2026-12-29 Windows: **1225 passed + 4 ignored**, plus 1 rdv test), then the six gates:
`judge_audit.py`, `inject_check.py`, `spv_check.py`, `cjk_cover_check.py`, `repo_consistency.py`, `commit_guard.py` (see `tools/`).

**Editor keys:** `Tab` gizmo mode · `↑/↓` tree selection · `F` filter · `Del` delete · `Backspace`/`F5` undo/redo ·
`Ctrl+D/C/V` duplicate/copy/paste · `Ctrl+S/O` save/reload project · `Home` focus · `PgUp/PgDn` asset paging.

**Game keys:** WASD move, LMB fire, RMB ADS, `Tab` camera mode, `1/2`/wheel weapon switch, `B` fire mode, `R` reload/respawn,
`G` grenade, `N` resupply/next wave, `F5` reload map, `Esc` menu.

**Multiplayer:** host `RV3D_NET=server RV3D_NET_ADDR=0.0.0.0:27015`, client `RV3D_NET=client RV3D_NET_ADDR=<host>:27015`;
for remote play run `rdv.exe 0.0.0.0:27020` and set `RV3D_NET_RDV` + `RV3D_NET_NAME` on both sides.

**Headless capture:** `RV3D_GPU=dgpu RV3D_HEADLESS=1 RV3D_HEADLESS_SIZE=640x400 RV3D_AUTOSTART=1 RV3D_SHOT_AT=2 RV3D_EXIT_AFTER=4`.

## Documentation

[`docs/ENGINE-PLAN.md`](./docs/ENGINE-PLAN.md) (engine roadmap & gates) · [`docs/PROGRESS.md`](./docs/PROGRESS.md) (iteration log) ·
[`docs/pitfalls.md`](./docs/pitfalls.md) (failure catalogue) · [`AGENTS.md`](./AGENTS.md) (engineering rules & open items) ·
[`docs/linux-native.md`](./docs/linux-native.md) · [`docs/HANDOFF-mobile.md`](./docs/HANDOFF-mobile.md) ·
[`docs/HANDOFF-2026-11-25.md`](./docs/HANDOFF-2026-11-25.md) · [`docs/reviews/2026-12-15/`](./docs/reviews/2026-12-15/README.md) ·
[`THIRD-PARTY-NOTICES.md`](./THIRD-PARTY-NOTICES.md) · [`docs/WEAPON-LICENCE-AUDIT.md`](./docs/WEAPON-LICENCE-AUDIT.md).

## Licence

One AGPL-3.0 core plus one AGPL §7 additional permission — pick one of three tracks:

| Track | Who | File | Cost |
|---|---|---|---|
| **1. Open source** | Anyone, any size | [`LICENSE`](./LICENSE) — GNU AGPL-3.0-or-later, verbatim | **Free, forever** |
| **2. Closed source, small** | Quarterly revenue **below CNY 30M** (annualized CNY 120M) | [`LICENSE-EXCEPTION.md`](./LICENSE-EXCEPTION.md) — AGPL §7 additional permission relieving §5(c)/§6/§13 for qualifying organizations | **Free, no application needed** |
| **3. Closed source, large** | Quarterly revenue **at or above CNY 30M** | [`LICENSE-COMMERCIAL.md`](./LICENSE-COMMERCIAL.md) — separate written licence | **Symbolic annual fee** |

A solo developer or small studio can ship a closed-source game with the engine and owe nothing (Track 2 is a written, irrevocable grant).
Large studios are invited to take Track 1 instead. At or above the quarterly revenue line the Track 2 permission does not apply:
AGPL-3.0-or-later applies in full (including §5(c), §6 and §13) unless a separate commercial licence is signed.
Track 2 uses AGPL §7 *additional permissions* (relaxing terms); Track 3 is a separate grant and never narrows anyone else's AGPL rights.

**Before redistributing:** ship `LICENSE` (full AGPL text), `NOTICE`, `THIRD-PARTY-NOTICES.md` and
`assets/fonts/OFL-NotoSansCJK.txt`; keep the CC BY attribution block in `docs/WEAPON-LICENCE-AUDIT.md` §4 for the 8 CC BY weapon models;
the remaining weapons use procedural models from `engine/guns`. CC0 props/textures come from Quaternius / Poly Haven / ambientCG / OpenGameArt
(per-item provenance in `THIRD-PARTY-NOTICES.md` §2b). CJK glyphs are derived from Noto Sans SC (SIL OFL 1.1) — keep the OFL text and attribution.
