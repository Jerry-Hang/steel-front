# 生成式贴图（本地 qwen-image-2.1-turbo）

> 2026-11-27 起：材质贴图用**本地出图模型**生成，不用数学公式硬算。

## 环境

- 服务：ComfyUI，`~/Desktop/ComfyUI.desktop` → `~/ai/bin/comfy-launch.sh`（端口 **8189**）
- 手动起（不开浏览器）：
  ```bash
  cd ~/ai/ComfyUI && setsid nohup ./venv/bin/python main.py \
      --listen 127.0.0.1 --port 8189 --reserve-vram 0.4 > /tmp/comfy_start.log 2>&1 &
  ```
- 模型（在 D 盘，经 `extra_model_paths.yaml` 挂进来）：
  - UNet：`qwen-image-2.1-turbo-Q4_K_M.gguf`
  - CLIP：`qwen3vl_8b_int8_convrot.safetensors`（type `qwen_image`）
  - VAE：`qwen_image_2.1_vae_bf16.safetensors`
- 采样：**8 步**、`cfg 1.0`、`euler` / `simple`、`denoise 1.0`
- 分辨率上限 **430 万像素** ⇒ 2048×2048 = 4.19 MP 是稳妥上限

实测耗时（本机 RTX 5060 Laptop 8GB + 30GB RAM，Q4_K_M 重卸载）：
1024² **36 s** / 2048² **111 s**（8 步）。

## 出图

```bash
python3 /tmp/comfy_gen.py <前缀> <宽> <高> "<提示词>" [seed] [steps]
# 打印生成的绝对路径（在 ~/ai/ComfyUI/output/）
```

提示词要点（材质类）：写明 **seamless tileable**、**orthographic top-down/flat front**、
**no shadows / no perspective / even diffuse lighting**、**photogrammetry albedo**，
再补材质细节词；写得越具体越像真材质。

## 接缝（必须做）

生成模型出的是"照片"，四条边对不上：实测 2048² 沥青左右接缝差 **23.6**，
而它自身像素标准差只有 20.4 —— **接缝和纹理本身一样大**，直接平铺就是网格状缝。

```bash
python3 tools/make_seamless.py in.png out.png [--size N]
```
做法：2×2 镜像拼贴后取正中心 ⇒ **逐字节可平铺**（实测接缝降到 0.0）。
代价是镜像对称：噪声类（沥青/混凝土/泥地/碎石）看不出；**有明确方向性的图案**
（砖的错缝、文字、栏杆）会看出来，那类应按砖块周期直接画。

## 已接入引擎的贴图

`src/engine/renderer/textures.rs` 里两个加载器**优先**读生成版，缺文件或
`RV3D_GEN_TEX_OFF=1` 时回退旧资产：

| 引擎插槽 | 生成版文件 | 旧资产 |
|---|---|---|
| 墙体皮肤（binding 7） | `assets/textures/marker_skin_bricks_generated.png`（1024²） | `marker_skin_bricks.png`（CC0 ambientCG） |
| 地面细节（binding 9） | `assets/textures/ground_detail_asphalt_generated.png`（512²） | `ground_detail_3way.png` / `_asphalt.png` |

另备 `marker_skin_concrete_generated.png`（无缝混凝土，1024²）供替换/对照。

## ⚠️ 已知：墙面"绒状花纹"**不是贴图造成的**

2026-11-27 排查（同机位 `RV3D_CAM='fly:-96,3,64:200,-6'`，640×400）：

| 对照 | 与基线差异 | 结论 |
|---|---|---|
| `RV3D_GEN_TEX_OFF=1`（砖→ambientCG） | 27.1% 像素 | 贴图确实换了 |
| `RV3D_SKIN_TEX=0` | **0.73%** | 皮肤贴图几乎不影响那片墙 |
| `RV3D_NO_PROP_ATLAS=1` | 48.8% | 图集也不是那块 |
| `RV3D_PROC_TEX=0` | 28.0%（灰度差仅 1.7） | 程序化贴图也不是 |
| **三者全关** | 花纹**仍在** | ⇒ 来自**片元里的程序化表面细节**（`window_dark` / 混凝土皮肤 / `is_canopy` 值噪声等），与贴图无关 |

⇒ **换贴图治不了那片墙**。下一步要动的是 `build.rs` 里 `flat_flag==2` 那条
marker 表面路径（世界尺度噪声 + 逐层窗带），不是贴图资产。

## 墙面"绒状/斜向点链"排查记录（2026-11-27 开查 → **2026-11-28 结案**）

### ✅ 结论：真凶是**程序化砖缝**（光照之后那段），不是任何贴图

`build.rs` 里 `if (abs(fnrm.y) < 0.6)` 那块"程序化表面细节"：竖向 **7.5cm** 一层砖、
横向 **24cm** 一块，阈值却是极窄的 `smoothstep(0.40, 0.5, …)`，而且**没有任何距离收敛**。
一个像素盖过 3.75cm 后这两个频率必然拍成斜向单像素点链。

**修法**：按**半波长**收敛 —— `fine_m = 1 - smoothstep(0.020, 0.050, dmax)`（砖缝）、
`fine_g = 1 - smoothstep(0.100, 0.300, dmax)`（污渍噪声）。

**效果（同机位，墙面区拉普拉斯均值）**：**19.57 → 4.54（−77%）**；
整幅 21.36% 像素变化。近景（1.7m 眼高、贴近墙）仍有竖向细纹与层线 ⇒ **细节没被删掉**。

### 排查过程（每一步都留数）



同机位 `RV3D_CAM='fly:-96,3,64:200,-6'`，640×400，无 HUD。
指标 = 墙面区域 `(60,40)-(300,200)` 的**拉普拉斯平均绝对值**（高频能量，越小越干净）。

| 试验 | 墙面 hf | 判定 |
|---|---|---|
| 基线 | **19.70** | — |
| 换生成的砖皮（vs ambientCG） | 19.70 | 皮肤**不是**来源 |
| 皮肤换纯灰 1024² | **19.57（与上一行逐位相同）** | 该墙**完全不采样皮肤** |
| `RV3D_SKIN_TEX=0` | 19.70（整图仅 0.73% 差） | 不是皮肤路径 |
| `RV3D_NO_PROP_ATLAS=1` | 整图 48.8% 差，花纹仍在 | 不是道具图集 |
| `RV3D_PROC_TEX=0` | hf≈19.7（灰度差仅 1.7） | 不是程序化贴图 |
| `RV3D_QUALITY=0`（无 SSAO） | 20.14 | 不是 SSAO/SSCS |
| `RV3D_NO_SHADOW=1` | 27.79（更脏） | 不是阴影 PCF |
| `grain` 加距离淡出（2~7cm 半波长收敛） | 19.57 | **grain 不是主因**（只降 0.13） |
| 参照：天空 / 路面 / 草地 | 2.20 / 1.32 / 11.90 | 只在几何上，不是全局后处理 |

8× 放大的结构：**单像素暗点连成斜向点链，周期约 3px** —— 典型的高频走样或有序抖动，
而不是噪声贴图（贴图放大会有纹理内容）。

**尚未排查**（下一步按此顺序）：
1. `sf_hash21` / `vnoise2` 的其它调用点（`flat_flag 0.5~2.5` 两块用了 0.55~0.75 周期/米，
   理论上不该产生 3px 周期；但 `window_dark` 的**盒式平均**在缩小时可能产生摩尔纹）；
2. `build.rs:2256` 的 `fract(sin(lane_x * 12.9898))` —— 一维逐像素哈希；
3. marker 的**程序化皮肤回退**（`procedural.rs::marker_skin`，`rows=4`/`u*4.0`）在
   `RV3D_SKIN_TEX=0` 时才启用，需要单独关它再测一次。

## 已落到代码的修正

`build.rs` 的立面程序化块里，`grain`（7 周期/米 ⇒ 波长 14cm）原来**没有任何距离收敛**，
现在按**半波长**收敛（一个像素盖过 7cm 就归零）。这是原理性修正（Nyquist），
保留；但它不是那片墙的主要原因（实测只降 0.13）。

## ⚠️ 2026-11-28 事故：一批"测量"其实读的是**旧截图**

排查"贴图上墙"时连续几次注入结果**逐位相同**，追下去发现：**渲染器根本没起来**。

```
ERROR steel_front::app_events] 渲染器初始化失败: 分配纹理 Image 内存失败:
                                 A device memory allocation has failed
```

原因是显存被占满（当时 GPU 7703 / 8151 MiB，其中一个训练进程占 7654 MiB）。
`ls -t /tmp/steel_front_*.png | head -1` 于是取到了**上一次**的图 —— 而我的脚本从不检查
"这次到底有没有产出新图"。

### 哪些结论作废、哪些有效

| 测量 | 日志里的 OOM | 有效？ |
|---|---|---|
| 砖缝修正 19.57 → 4.54 | **0 行** | ✅ **有效**（已提交 525b8a6） |
| 贴图上墙 5.95 / 3.84 / 洋红探针 | **2 行** | ❌ **全部作废**（读的是旧图） |

### 规矩（写进工具）

**取证脚本必须先确认"本帧真的产出了新图"**：比较截图 mtime 是否晚于进程启动时间，
并 `grep -c "分配纹理 Image 内存失败"` 必须为 0。否则整个结论作废。

> 教训 37 的同类：**截图可能是"崩溃前的最后一帧"**；这里是"**根本没截到，拿到的是上一张**"。

## 2026-11-30：核显可用 + 三个"看起来像 bug"的真原因

### 1. 610M 可以出图（dGPU 让给训练）

```
RV3D_GPU=igpu ... → 设备: AMD Radeon 610M (RADV RAPHAEL_MENDOCINO)（INTEGRATED_GPU）
```
640×400 单帧取证可用，日志 **OOM=0**，截图 mtime 是新的。

### 2. 采样器是 CLAMP ⇒ 米制 UV 必须自己 `fract`

我第一版直接 `textureSample(marker_skin_tex, texture_sampler, wuv / 2.0)`，`wuv` 是世界坐标
（±100 米）⇒ UV 远在 [0,1] 之外 ⇒ **CLAMP 到边缘像素** ⇒ 采出来是常量。
"改了但纹丝不动"三个小时就卡在这里。改成 `fract(wuv / 2.5)` 后立刻能看到砖纹。

### 3. 建筑走的是 **marker 分支**（`flat_flag > 0.5`），已用三色探针证实

同帧染色计数：地面=洋红 5816px、marker=绿 12555px、枪槽=蓝 0px。
⇒ 想给楼体加材质，代码必须写在 `if (input.flat_flag > 0.5) { … }` 里、
`let lit = apply_lighting(input, base);` **之前**。

### ⚠️ 但"贴图上墙"实测**没有变好**，所以没提交

同机位近景（640×400，眼高 1.6m，墙区 `(40,60)-(300,220)`）：

| 版本 | 标准差 | 高频（拉普拉斯） |
|---|---|---|
| 不开墙贴图 | 15.11 | **6.80** |
| tile 2.5m、幅度 3.0 | 14.82 | **4.32** |

即：**砖纹理的亮度在游戏距离上被 mip 平均成很低的对比，接上去只起"抹平"作用**，
不是加细节 ⇒ 按项目规矩（视觉改动必须两个数都变好）**不提交**，代码已撤出。

### 下一步（有明确判据）

要真正做出"墙有材质"，需要**专为墙生成的、大尺度脏污/剥落**贴图（不是砖的近景细节）：
tile 取 **6–8m**，只用其**亮度对比**，并给出与现在的对照：
墙区标准差 **↑**（细节增加）且整幅高频 **不上升**（无走样）。
生成提示词走 `seamless weathered concrete plaster wall, large patches, stains, top-down flat`。
