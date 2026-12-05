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

## 任务 1（最高优先）　修 `downtown_*` 资产的两面盲墙（根因已定位）

### 已定位的根因（上一轮实证，已入库 `docs/PROGRESS.md`）

「棕色无窗方块」= GLB 道具 `downtown_large.glb`（`(1,3)` shop_block 中列 `(-82.50, 0.00, 27.50)`，
`yaw = π`、`scale = 0.571`）。问题不在引擎：**该资产只有 `+Z` 与 `-X` 两面建了立面**
（`+Z` 1,789 外朝三角 / `-X` 1,395），**`-Z` 与 `+X` 是盲墙**（`dark_window_tris = 0`）；
而 `city.rs:692-697` 固定按 `-Z` 当正面置 `yaw = π`，正好把两面盲墙转向街面与相机。
`downtown_medium` / `downtown_small` 同构。

### 要做的事

1. **资产侧修**（首选）：让 `downtown_large` / `downtown_medium` / `downtown_small` **四面都有窗洞**
   （prompt: 「东欧板楼，四立面统一开窗，转角处不断窗带」）。生成器在
   `tools/blender/build_city_kit.py` / `import_external.py`，改完用 `preview_glb.py` 出四视图**肉眼确认**。
2. **不要**用「改 `city.rs` 的 yaw」绕过：那只会把盲墙转到背面，且会把真实门廊转到街背面。
3. 若某型号确实是「单侧临街、背面盲墙」的合法设计，**必须**在 `city.rs` 的摆放逻辑里
   按朝向选择型号（背面贴邻楼），并在 PROGRESS 写清判据 —— 但不许留成"随机翻转"。

### 验收（我查什么）

- 三个 `downtown_*` GLB：**每一面的 `dark_window_tris > 0`**（给我逐面数字，别只给总数）；
- 引擎同机位（`fly:-97,1.7,62:0,0`，900x560）该区域 `[560..700, 120..260]`：
  均值从 `[84.5, 66.2, 51.3]` 明显上升、`dark_px(<60)` 明显下降，且**天空/路面区域 0.0% 变化**；
- `propdraw:` 顶点数与改动前对比（资产改动必须报几何量）；
- 六道闸门全绿；资产文件名与尺寸契约**不变**（`city.rs` 按占地摆放，改大改小会插进邻居）。

---

## 任务 2　按审计清单修文档漂移（只改文档，不改码）

`docs/AUDIT-2026-12-05.md` 里列出的漂移**我抽查三条都成立**，请逐条修：

| 位置 | 现在写的 | 实测 |
|---|---|---|
| `AGENTS.md` 命令数 | 注册项 **37** | **38**（`plugin.list` 的 `reg.add_command("plugin.list", …)` 写法不被那条严格正则匹配） |
| `AGENTS.md` 地面细节 | `GROUND_DETAIL_SIZE=256`、`2.0/256 == 0.0078125` | `procedural.rs:521` = **512**，半值 **0.00390625** |
| `AGENTS.md` 道具分桶 | `merge_binned(cell=40m)` | `gpu_layout.rs:258` `PROP_BIN_CELL_M = 10.0` |
| `docs/JUDGE-DEBT.md` | `187/189`、"剩余 `glb_skin_bind_pose_…`" | `judge_audit` 报 `193/195`，剩余两条是 `obstacles_are_identical_with_and_without_assets` / `scale_factor_doubles_per_handle_length` |
| `AGENTS.md` 未结案第 1 条 | 「`config.rs` 不读 `pt_enable`」 | 已能读写 ⇒ 该条过期，应删或改 |

另外审计里报的 `INSTANCE_BUFFER_ELEMS = 83779`、`#[allow` 实测 **95 处**、`linux-native.md §21.81(a)`
断链，请一并核对后改。**改完必须重报 `wc -c AGENTS.md`（硬上限 65,536 B）**。

验收：上述每一格都能在文件里 grep 到新值；`AGENTS.md` 仍 < 57,344 B；六道闸门全绿。

---

## 任务 3　GPU 蒙皮：按 `docs/PLAN-gpu-skin.md` 落地**第 1 步**（只做一步）

方案文档已入库 `344a7c4`。请只实施**第一步**（最小可验证、可单独 commit 的一步），我审查后再说第二步。
要求：

- 先说清这一步"改什么 / 怎么验证 / 失败怎么回滚"，再动手；
- 不许动 mesh 管线（士兵继续走传统 VERTEX+FRAGMENT，理由见方案文档里 50 顶点/96 图元上限）；
- 顶点格式若要扩（`JOINTS_0/WEIGHTS_0`），**必须**同步改五处重排点与 `stride` 断言，
  并按教训 15 把"三处副本同源"的编译期 `assert!` 收口；
- 判据要能红：新增的每条断言都要写清"注入什么会红"，并记账到 `injections.txt` / `judge_claims_verified.txt`。

验收：`cargo build --release` 0 警告、`cargo test --release` 全绿、新增判据有注入记录、
`RV3D_VALIDATION=1` 跑一轮 VUID=0、并给出"改前/改后"的可比数字（fps 用窗口内帧数/窗口时长，
1 对噪声 ±20%，见教训 43/45）。

---

