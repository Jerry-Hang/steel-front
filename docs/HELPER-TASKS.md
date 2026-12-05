# Steel Front — 帮手任务单（2026-12-05，第 2 版）

仓库：`/home/jerry/Work/steel-front`　基线：`9e3c72b`（工作区干净，六道闸门全绿，1093 passed）
分工：你出**改动 / 结论 / 文档**，我（lead）只做**审查与合并** —— 我不写这些代码，你的产出我按下面的"验收"逐条查文件。

**硬规矩**
- 不要 `git commit` / `git push`（我统一提交）
- **一次只跑一个 cargo**（12GB 内存）
- 取证一律无窗口：`RV3D_GPU=igpu RV3D_HEADLESS=1 …`，**绝不启可见窗口**
- 改中文文档注意 `python3 tools/cjk_cover_check.py`：字模表缺字只能**改写文案**，别加字模
- 临时诊断代码**必须回退**，`git diff` 里不许留调试打印

---

## 任务 1（最高优先）　回炉 `547a750`：删掉士兵 `flat_flag=1.05` 分支，并把假判据换成实测判据

### 已完成的事实（审计结论，已入库 `docs/PROGRESS.md`）

- `parts.rs:344-352` 给士兵 `tint.w = 6.0` ⇒ `build.rs:193-197` 判成 `flat_flag = 1.25` + `authored_mesh = true`；
- `build.rs:198-202` 的士兵分支**在其后**覆盖成 `1.05` ⇒ 掉出 authored 档；
- 砌体皮肤闸是 `flat_flag < 1.02`（`build.rs:1161`）⇒ **1.25 和 1.05 都不吃砖**，这条改动不可能去砖纹；
- `authored_mesh` 唯一消费者是 `build.rs:236`（`output.fade = 1.0`）⇒ 士兵现在会**距离淡出**，
  且重新受 `window_dark` / `glass_shade` 影响。+28% 亮度是真的，但归因错了。

### 要做的三件事

1. **删掉士兵分支**（`build.rs:198-202` 那 5 行）与 `SOLDIER_INSTANCE_BASE/COUNT` 两个常量
   （若常量在别处还被引用则保留常量、只删 `flat_flag` 赋值）。目标：士兵回到 1.25（authored）。
   ⚠ 如果你判断"士兵确实需要距离淡出"，**不要靠掉出 authored 档顺带得到**，要显式给士兵段写
   `output.fade = …` 并在 PROGRESS 里说明理由与实测。
2. **把 `soldier_flat_flag_matches_the_renderer_constant` 换成实测型判据**：现行写法只断言
   `build.rs` 里**存在**字符串 `output.flat_flag = 1.05;` —— 分支永不生效它也会绿（假判据，教训 14/46）。
   建议判据形态：断言"士兵段**不再**覆盖 `flat_flag`"（即那段代码不存在），或断言 authored 判定
   与士兵段**求值顺序**不会互相覆盖；并在注释里写清它为什么能红。
3. **`docs/PROGRESS.md` 补一条更正**：说明 `547a750` 的结论作废、回退理由、以及"1.00 是基线"这个
   错误说法不再成立（判据台账/注释里若有同样说法一并改）。

### 验收（我查什么）

- `grep -n "flat_flag = 1.05" build.rs` ⇒ **0 命中**；
- 新判据在"故意把士兵段加回去"时**必须红**（把注入结果写进 `tools/injections.txt` +
  `tools/judge_claims_verified.txt`，并在注释里写明注入点）；
- `docs/PROGRESS.md` 有更正条目；六道闸门全绿；
- ⚠ 不要 `git commit`（我提交）。

---

## 任务 2　定位街景中央「棕色无窗方块」

### 已排除（**不要再重跑这 5 条**）

| 假设 | 我的实测 |
|---|---|
| 立面贴图把窗盖住 | `RV3D_GEN_TEX_OFF=1`：该块 82.3 vs 81.7（无差） |
| 调色板墙色非中性、窗带判据跳过 | 全 palette 临时改 `CONCRETE_LIGHT`：均值/std **逐位不变** |
| LOD 代理无窗 | `RV3D_NO_PROP_LOD=1`：依然空白 |
| 烘焙 chunk（旧资产） | `city_chunks_enabled()` 要求 `RV3D_CITY_CHUNKS=1`，本机未设 ⇒ 路径没跑 |
| 资产本身没窗 | `preview_glb.py` 四视图：四面都有 punched openings |

### 唯一留下的线索

`RV3D_DEBUG_VCOL=1` 读该块 `flat_flag ≈ 0.89~1.0`；同场景 `downtown` 楼读 **1.25**（Authored）。
编码：R 通道写 `flat_flag/3.0` 到 **sRGB** 帧缓冲 ⇒ 读图必须解码 `((p+0.055)/1.055)^2.4 * 3`。

### 建议步骤

1. `src/engine/props.rs` 的 `merge` 出口加**一次性**日志，打印合并后前 N 个实例的 `tint.w`
   与每 bin 的实例数 —— 先确认 GLB 道具路径给的是不是 6.0；
2. 若确是 6.0 ⇒ 那盒子不是道具，去 `city.rs` 找"会画 13m 高深色盒子"的路径
   （已知：`canonical.is_none()` 时核心盒可见；`block_edges` 只生成 0.55m 路缘）；
3. 复现机位（固定）：
```
RV3D_GPU=igpu RV3D_HEADLESS=1 RV3D_HEADLESS_SIZE=900x560 RV3D_AUTOSTART=1 \
RV3D_SHOT_AT=9 RV3D_EXIT_AFTER=13 RV3D_EDIT=1 RV3D_NO_HUD=1 RV3D_CAM='fly:-97,1.7,62:0,0'
```
盒子在图中约 `x 520..760, y 90..300`。附近道具：`building_tall(-97.0, 27.5)`、
`downtown_large(-82.5, 27.5)`、`building_block(-68.0, 27.5)`。

### 交付与验收

- `docs/PROGRESS.md` 一节 = **根因结论**（一句话）+ 证据（日志行 / 数值 / 截图路径）；
  若顺手修好了，附 A/B 两数 + "其余区域 0.0%" 的证明；
- 允许只交"结论 + 证据 + 下一步"；临时日志必须回退。

---

## 任务 3　规划：GPU 逐顶点蒙皮 + 材质贴图接入（只写文档）

产出 `docs/PLAN-gpu-skin.md`，**不改 `src/`**。要本仓具体文件/函数/行号，不要泛泛而谈：

1. **现状**：CPU 蒙皮与姿势烘焙已打通（`src/engine/skin.rs`、`src/engine/anim.rs`）；
   `soldier.glb` 1082 顶点 / 540 三角形，走 `SOLDIER_INSTANCE_BASE=83011` 传统管线实例。
   核实每帧 CPU 蒙皮代价在哪、每 NPC 多少次矩阵乘，有无实测数据。
2. **两条路线对比**：
   - A：顶点加 `JOINTS_0/WEIGHTS_0`，骨骼矩阵进 storage/UBO，顶点着色器 4 权重混合；
     说明 `Vertex`（现 44 B：pos/color/uv/normal，`gpu_layout.rs:64-71`）如何扩、
     `stride` 契约怎么改、哪些断言会红（`gpu_layout.rs:43`、`renderer/tests_geom.rs` 槽位测试）。
   - B：保持 CPU 蒙皮但分帧摊销（每 NPC 每 N 帧更新 + 插值）。
   - 必须说明 mesh 路径每 workgroup 只能输出 50 顶点 / 96 图元（`build.rs::MeshOutput`，
     见 `gpu_layout.rs:219` 注释）对两条路线各意味着什么。
3. **风险清单**：顶点格式变更导致"属性整体错位且不报 VUID"；`INSTANCE_BUFFER_ELEMS` 三处副本同源；
   阴影 pass 用同一套布局；`SOLDIER_MESH_VERTS=4096` 是否够。
4. **分步计划**：4–6 步，每步写改哪些文件、怎么验证、失败怎么回滚。
5. **验收判据**：可测数字（fps / CPU 时间 / 顶点数 / VUID=0）+ 噪声底怎么量
   （教训 43/45：fps 必须是窗口内帧数/窗口时长；1 对噪声 ±20%）。

验收：文档落地 + `docs/PROGRESS.md` 加一行指针；`src/` 零改动。

---

## 任务 4　审计：判据台账与文档一致性巡检（只读，出清单）

我这轮改过 AGENTS，可能有新的漂移。请**只读**巡检并交一份清单（放 `docs/AUDIT-2026-12-05.md`）：

1. 用 `python3 tools/judge_audit.py` 取当前真实数字（我这边是 `193 / 共 195`），
   核对 `AGENTS.md` 里写的数字、`docs/JUDGE-DEBT.md` 里记的欠账条目**是否一致**；
   ⚠️ 已知 `JUDGE-DEBT.md` 里写的两条剩余项与实际**不同**（它写 `glb_skin_bind_pose_…`，
   而 `judge_audit` 实际报的是 `obstacles_are_identical_with_and_without_assets`）—— 请确认并指出。
2. 抽查 `AGENTS.md` 里所有**带行号**的引用（如 `parts.rs:1280`、`gpu_layout.rs:64-71`、
   `build.rs:112-115`、`plugin.rs:403`），逐条 `sed -n` 核对是否指向它声称的东西，
   列出**错的行号**（行号漂移是最常见的过期原因）。
3. 核对 `AGENTS.md` 声称的常量值与源码（用 `rg --fixed-strings "const NAME"` 打整行看，别写正则）。
4. 报告 `AGENTS.md` 字节数（当前 56,898 B，硬上限 65,536）。

验收：`docs/AUDIT-2026-12-05.md` 存在，每条结论都带"文件:行号 + 原文片段 + 判定（对/错/已漂移）"。
**不要顺手改代码或文档**，只出清单 —— 我按清单决定改哪条。

---

## 我审查时用的六道闸门

```bash
cargo build --release            # 0 警告只能用这个验（check/test 都不算）
cargo test --release
python3 tools/cjk_cover_check.py
python3 tools/commit_guard.py --scan .
python3 tools/judge_audit.py
python3 tools/judge_audit.py --self-test
```

## 对齐用的已知数字（别量出第三套口径）

- `cargo test --release`：**1093 passed**
- `judge_audit`：`claim_coverage: 已验证 193 / 共 195`
- 士兵区域（无砖纹）：均值 **46.3** / std **36.64**；（有砖纹）：**36.2** / **41.07**
- `AGENTS.md`：**56,898 B**
