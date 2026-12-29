//! 外部资产导入管线（2026-08-26 用户决策：取消全程序化限制，引入外部模型/贴图）
//! - 模型：glTF 2.0 GLB（JSON chunk + BIN chunk）——零第三方依赖手写解析
//! - 摆放：`assets/props/*.glb` 目录扫描（见 `props.rs::load_dir`）
//!
//! 2026-09-08：删除手写 OBJ 解析器与 Windows GDI+ 图片解码模块。前者从未被任何加载路径
//! 调用过（仓库内也没有 .obj 资产，建模管线是 Blender → GLB），后者被 `image` crate 取代
//! （`renderer.rs::init_texture`），且带一个 `static mut` 的 UB 隐患。两条都是纯死代码，
//! 需要时从 git 历史取回即可。

/// 导入网格（位置/法线/UV/顶点色，逐面平台化单位数据）
#[derive(Debug, Clone)]
pub struct ImportedMesh {
    /// 每顶点：pos(3) + normal(3) + uv(2) + 材质基色(3)（2026-08-27：多材质模型逐顶点保留）
    pub verts: Vec<[f32; 11]>, // pos(3) normal(3) uv(2) color(3)
    pub indices: Vec<u32>,
    /// 默认材质基色（模型无 COLOR_0 时的兜底）
    pub base_color: [f32; 3],
}

impl ImportedMesh {
    pub fn empty() -> Self {
        Self { verts: Vec::new(), indices: Vec::new(), base_color: [0.7, 0.7, 0.7] }
    }
}

// ---------------------------------------------------------------------------
// GLB（glTF 2.0 二进制）：JSON chunk（用 llm_cmd 迷你 JSON 解析器，零依赖）+ BIN chunk
// ---------------------------------------------------------------------------
/// 顶点包围盒 `(lo, hi)`。没有顶点 ⇒ `None`。
///
/// 抽成纯函数是因为编辑器的"实例尺寸"完全取决于它 —— 尺寸判据必须能单独测，
/// 而不是绑在"某个 GLB 解析出来对不对"上。
pub fn mesh_bounds(mesh: &ImportedMesh) -> Option<([f32; 3], [f32; 3])> {
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for v in &mesh.verts {
        for k in 0..3 {
            lo[k] = lo[k].min(v[k]);
            hi[k] = hi[k].max(v[k]);
        }
    }
    if lo.iter().any(|x| !x.is_finite()) || hi.iter().any(|x| !x.is_finite()) {
        return None;
    }
    Some((lo, hi))
}

/// 切出 GLB 的 JSON 块与 BIN 块。
///
/// 🔴 **唯一真源**：几何解析（`parse_glb`）与贴图解析（`asset_texture`）都必须走这里。
/// 两边各自切一遍的话，越界处理迟早分叉 —— 而 `json_len` 来自**文件头**，是不可信输入
/// （2026-09-26 变异模糊发现的一次真 panic，判据
/// `glb_parser_never_panics_on_mutated_bytes_and_keeps_indices_in_range`）。
///
/// 返回的 JSON 是**持有所有权**的（`Box::leak` 到 `'static`）：
/// 调用方一次解析用一次，泄漏量与一次解析的树大小同阶；换来的是签名简单到不会用错。
pub fn glb_chunks(bytes: &[u8]) -> Result<(&'static crate::llm_cmd::Json, &[u8]), String> {
    if bytes.len() < 20 || &bytes[0..4] != b"glTF" {
        return Err("非 GLB 文件（缺少 glTF magic）".into());
    }
    let json_len = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as usize;
    let json_end = 20usize
        .checked_add(json_len)
        .filter(|&e| e <= bytes.len())
        .ok_or_else(|| {
            format!(
                "GLB JSON 块长度越界：头里写 {json_len} 字节，实际只剩 {}",
                bytes.len().saturating_sub(20)
            )
        })?;
    let json_str = std::str::from_utf8(&bytes[20..json_end]).map_err(|_| "GLB JSON 非 UTF-8")?;
    let json = crate::llm_cmd::parse_json_fn(json_str)
        .map_err(|e| format!("GLB JSON 解析失败: {e}"))?;
    let bin_start = json_end;
    let bin = if bin_start + 8 <= bytes.len() {
        let blen = u32::from_le_bytes([
            bytes[bin_start],
            bytes[bin_start + 1],
            bytes[bin_start + 2],
            bytes[bin_start + 3],
        ]) as usize;
        &bytes[bin_start + 8..(bin_start + 8 + blen).min(bytes.len())]
    } else {
        &[]
    };
    Ok((Box::leak(Box::new(json)), bin))
}

pub fn parse_glb(bytes: &[u8]) -> Result<ImportedMesh, String> {
    let (json, bin) = glb_chunks(bytes)?;
    // 遍历全部 mesh 的 primitives（多材质合并：一个 GLB = 一个 ImportedMesh）
    let meshes = json
        .get("meshes")
        .and_then(|m| m.as_arr())
        .ok_or("GLB 无 mesh".to_string())?;
    let mut out = ImportedMesh::empty();
    let mut vert_offset = 0u32;
    for m in meshes {
        let prims = m
            .get("primitives")
            .and_then(|p| p.as_arr())
            .ok_or("primitive 缺失".to_string())?;
        for prim in prims {
            let base_color = match prim.get("material").and_then(|v| v.as_f64()) {
                Some(mi) => json
                    .get("materials")
                    .and_then(|v| v.as_arr())
                    .and_then(|v| v.get(mi as usize))
                    .and_then(|v| v.get("pbrMetallicRoughness"))
                    .and_then(|v| v.get("baseColorFactor"))
                    .and_then(|v| v.as_arr())
                    // 🔴 必须查长度（2026-10-19 外部复核指出）：`"baseColorFactor": [1.0]`
                    // 会让 c[1]/c[2] 直接越界 **panic** —— 一个合法 JSON token 就能打死进程。
                    .filter(|c| c.len() >= 3)
                    .map(|c| [c[0].as_f64().unwrap_or(0.7) as f32, c[1].as_f64().unwrap_or(0.7) as f32, c[2].as_f64().unwrap_or(0.7) as f32])
                    .unwrap_or([0.7, 0.7, 0.7]),
                None => [0.7, 0.7, 0.7],
            };
            append_prim(&json, bin, prim, base_color, &mut out, &mut vert_offset)?;
        }
    }
    Ok(out)
}

/// accessor 布局（已验界）：`assets::read_acc` 与 `skin::read_acc_f32` 共用这一份。
pub(crate) struct AccessorSpan {
    /// 起始字节偏移（`bufferViews[].byteOffset` + `accessors[].byteOffset`）
    pub base: usize,
    /// 相邻元素的字节间距（有 `byteStride` 用 stride，否则 `comps * step`）
    pub elem_stride: usize,
    /// 单个分量的字节宽
    pub step: usize,
    pub count: usize,
    pub ctype: u32,
    pub normalized: bool,
}

/// 🔴 解析并验证一个 accessor 的字节布局（第 27 批；未结案 #4：GLB `byteStride` 敌意值 fail-closed）。
///
/// 以前 `byteStride: 0` 被静默当成「密集」、其余任意值照读（1/2/3... 顶多重叠读）——
/// 读出来的**仍是合法浮点数** ⇒ 不崩不报、几何静静乱掉。现在按 glTF 2.0 硬约束：
/// `byteStride ∈ [4,252]` 且 4 的倍数、且不小于该 accessor 元素大小；accessor 的字节范围
/// 必须落在所属 `bufferView.byteLength` 内（只看 BIN 总长会跨界读邻块，同样全是合法浮点数）
/// 且落在 BIN 内。
///
/// 另：`count` 必须**先验域**（`f64 as usize` 是饱和转换：负数→0、1e300→usize::MAX），
/// 并在分配之前用 `count ≤ bin.len()/step + 1` 挡住离奇分配请求（防 OOM abort / capacity overflow）。
/// `count` / `componentType` 是 glTF accessor 必填字段：缺了就明说缺，不许兜底成 0 或 FLOAT。
pub(crate) fn accessor_span(
    json: &crate::llm_cmd::Json,
    bin: &[u8],
    idx: usize,
    comps: usize,
) -> Result<AccessorSpan, String> {
    let acc = json
        .get("accessors")
        .and_then(|a| a.as_arr())
        .and_then(|a| a.get(idx))
        .ok_or("accessor 缺失")?;
    let count_raw = acc
        .get("count")
        .and_then(|c| c.as_f64())
        .ok_or("accessor 缺 count")?;
    if !count_raw.is_finite() || count_raw < 0.0 || count_raw > usize::MAX as f64 / 2.0 {
        return Err(format!("accessor count 非法（{count_raw}）"));
    }
    let count = count_raw as usize;
    let ct_raw = acc
        .get("componentType")
        .and_then(|c| c.as_f64())
        .ok_or("accessor 缺 componentType")?;
    if !ct_raw.is_finite() || ct_raw < 0.0 || ct_raw > u32::MAX as f64 {
        return Err(format!("accessor componentType 非法（{ct_raw}）"));
    }
    let ctype = ct_raw as u32;
    let normalized = acc.get("normalized").and_then(|b| b.as_bool()).unwrap_or(false);
    // 不受信的 JSON 数字转 `usize` 必须**先验域**（2026-10-19 外部复核指出）：
    // `f64 as usize` 饱和转换 ⇒ 负数→0、`1e300`→`usize::MAX`，随后 `+`/`*` 在 release 下回绕。
    fn raw_offset(v: Option<f64>, field: &str) -> Result<usize, String> {
        match v {
            None => Ok(0),
            Some(x) => {
                if !x.is_finite() || x < 0.0 || x > usize::MAX as f64 / 2.0 {
                    return Err(format!("GLB {field} 非法（{x}）"));
                }
                Ok(x as usize)
            }
        }
    }
    let bv = raw_offset(acc.get("bufferView").and_then(|b| b.as_f64()), "bufferView")?;
    let bview = json
        .get("bufferViews")
        .and_then(|b| b.as_arr())
        .and_then(|b| b.get(bv))
        .ok_or_else(|| format!("GLB accessor 引用的 bufferViews[{bv}] 不存在"))?;
    let view_off = raw_offset(
        bview.get("byteOffset").and_then(|b| b.as_f64()),
        "bufferViews[].byteOffset",
    )?;
    // byteLength 是 glTF 必填字段：缺了就只能拿整个 BIN 当上界 ⇒ 跨界读邻块没人拦。
    let view_len = match bview.get("byteLength").and_then(|b| b.as_f64()) {
        Some(v) => raw_offset(Some(v), "bufferViews[].byteLength")?,
        None => return Err("GLB bufferViews[] 缺 byteLength".to_string()),
    };
    let acc_off = raw_offset(
        acc.get("byteOffset").and_then(|b| b.as_f64()),
        "accessors[].byteOffset",
    )?;
    let base = view_off
        .checked_add(acc_off)
        .ok_or("GLB accessor byteOffset 相加溢出")?;
    let stride = match bview.get("byteStride").and_then(|b| b.as_f64()) {
        None => None,
        Some(v) => {
            let st = raw_offset(Some(v), "bufferViews[].byteStride")?;
            if !(4..=252).contains(&st) || st % 4 != 0 { // byte_stride_spec_range
                return Err(format!(
                    "GLB bufferViews[].byteStride 非法（{st}）：必须为 4..=252 且是 4 的倍数"
                ));
            }
            Some(st)
        }
    };
    // 分量字节宽。未知 componentType 必须报错：整型按 4 字节 FLOAT 读出来仍是合法浮点数。
    let step = match ctype {
        5120 | 5121 => 1, // BYTE / UNSIGNED_BYTE
        5122 | 5123 => 2, // SHORT / UNSIGNED_SHORT
        5125 | 5126 => 4, // UNSIGNED_INT / FLOAT
        other => return Err(format!("GLB accessor 不支持的 componentType {other}")),
    };
    let elem_bytes = comps
        .checked_mul(step)
        .ok_or("GLB accessor 元素大小溢出")?;
    if let Some(st) = stride {
        if st < elem_bytes {
            return Err(format!(
                "GLB bufferViews[].byteStride ({st}) 小于该 accessor 元素大小 {elem_bytes}（{comps} 分量 × {step} 字节）"
            ));
        }
    }
    let elem_stride = stride.unwrap_or(elem_bytes);
    // 🔴 先验界，再分配：`count` 直接来自不可信 JSON，`Vec::with_capacity(count*comps)` 写在
    // 越界检查之前会在畸形输入上先按几十亿元素要内存（Windows / overcommit=2 下直接 abort）。
    let count_cap = bin.len() / step.max(1) + 1;
    if count > count_cap {
        return Err(format!(
            "GLB accessor: count {count} 超出二进制块能容纳的上界 {count_cap}（bin {} 字节 / 每元素至少 {} 字节）",
            bin.len(),
            step.max(1)
        ));
    }
    // accessor 整体必须落在 bufferView 内（view 长度来自文件声明），且落在 BIN 内（view 可能虚报）。
    let span_bytes = if count == 0 {
        0
    } else {
        (count - 1)
            .checked_mul(elem_stride)
            .and_then(|v| v.checked_add(elem_bytes))
            .ok_or("GLB accessor 跨度溢出")?
    };
    let view_end = acc_off
        .checked_add(span_bytes)
        .ok_or("GLB accessor 跨度溢出")?;
    if view_end > view_len {
        return Err(format!(
            "GLB accessor 越界：范围 {acc_off}..{view_end} 超出 bufferViews[].byteLength {view_len}"
        ));
    }
    let bin_end = base
        .checked_add(span_bytes)
        .ok_or("GLB accessor 跨度溢出")?;
    if bin_end > bin.len() {
        return Err(format!(
            "GLB accessor 越界：绝对范围 {base}..{bin_end} 超出 BIN {} 字节",
            bin.len()
        ));
    }
    Ok(AccessorSpan {
        base,
        elem_stride,
        step,
        count,
        ctype,
        normalized,
    })
}

/// 追加单个 primitive（accessor 密集布局；顶点色=材质 baseColor；顶点/索引偏移拼接）
fn append_prim(
    json: &crate::llm_cmd::Json,
    bin: &[u8],
    prim: &crate::llm_cmd::Json,
    base_color: [f32; 3],
    out: &mut ImportedMesh,
    vert_offset: &mut u32,
) -> Result<(), String> {
    let _ = prim.get("material");
    // accessor 读取（componentType 感知 + **byteStride 感知**）
    // 解析与验界统一在 `accessor_span`（第 27 批与 `skin::read_acc_f32` 共用同一份 ——
    // 以前两份实现，stride/越界校验只改一边就漏一条静默错读路径）。
    // 整型分量必须按 glTF 的 `normalized` 标志换算：Blender 5.x 导出的 COLOR_0 就是
    // VEC4 + UNSIGNED_SHORT + normalized，直接取原值会得到 0..65535 当 albedo 用。
    fn read_acc(json: &crate::llm_cmd::Json, bin: &[u8], idx: usize, comps: usize) -> Result<Vec<f32>, String> {
        let sp = accessor_span(json, bin, idx, comps)?;
        let div = match (sp.ctype, sp.normalized) {
            (5120, true) => 127.0,
            (5121, true) => 255.0,
            (5122, true) => 32767.0,
            (5123, true) => 65535.0,
            _ => 1.0,
        };
        let mut out = Vec::with_capacity(sp.count * comps);
        for i in 0..sp.count * comps {
            let b = sp.base + (i / comps) * sp.elem_stride + (i % comps) * sp.step;
            if b.checked_add(sp.step).map_or(true, |end| end > bin.len()) {
                return Err("GLB accessor 越界".into());
            }
            let v = match sp.ctype {
                5125 => u32::from_le_bytes([bin[b], bin[b + 1], bin[b + 2], bin[b + 3]]) as f32,
                5123 => u16::from_le_bytes([bin[b], bin[b + 1]]) as f32,
                5122 => i16::from_le_bytes([bin[b], bin[b + 1]]) as f32,
                5121 => bin[b] as f32,
                5120 => bin[b] as i8 as f32,
                5126 => f32::from_le_bytes([bin[b], bin[b + 1], bin[b + 2], bin[b + 3]]),
                other => unreachable!("componentType {other} 已在 accessor_span 被拒"),
            };
            out.push(v / div);
        }
        Ok(out)
    }
    // 属性缺失时**必须返回空**，不能退回 accessor 0：旧写法 `unwrap_or(0.0)` 会把
    // accessor 0（通常是 POSITION）当成缺失的法线/UV/索引来读，于是"没有 UV 的网格"
    // 拿到的是"位置当 UV"，几何与着色全错却零报错。下游已按长度做了兜底
    // （法线缺 → (0,1,0)，UV 缺 → (0,0)），空向量才是安全值。
    // 🔴 2026-09-26：**accessor 读失败**与**属性缺失**是两件事，以前被 `unwrap_or_default()`
    // 合并成一件 —— 坏 accessor 退化成"空属性"，错误信息于是变成"缺少 POSITION"
    // （把人指向错的方向）；NORMAL/UV 更糟：它们本来就有"缺了就回退默认值"的兜底，
    // 一个读不了的 accessor 会伪装成"这个模型没导出法线"，纯平着色下看不出异常。
    // ⇒ **属性缺失走默认值，accessor 读不了就报错**（判据
    // `glb_broken_normal_accessor_is_not_silently_dropped`）。
    let attr = |name: &str, comps: usize| -> Result<Vec<f32>, String> {
        match prim.get("attributes").and_then(|a| a.get(name)).and_then(|p| p.as_f64()) {
            Some(i) => read_acc(json, bin, i as usize, comps)
                .map_err(|e| format!("GLB {name}: {e}")),
            None => Ok(Vec::new()),
        }
    };
    let pos = attr("POSITION", 3)?;
    let nrm = attr("NORMAL", 3)?;
    let uv = attr("TEXCOORD_0", 2)?;
    // 顶点色（Blender 烘焙 COLOR_0；有则优先于材质基色）。分量数按 accessor 的 type 取，
    // 后面也必须按同一个数寻址——写死 4 会让 VEC3 颜色逐顶点错位，越界后静默退回基色。
    let col = prim.get("attributes").and_then(|a| a.get("COLOR_0")).and_then(|p| p.as_f64());
    let mut col_stride = 0usize;
    let colv = if let Some(ci) = col {
        let ty = json
            .get("accessors")
            .and_then(|a| a.as_arr())
            .and_then(|a| a.get(ci as usize))
            .and_then(|a| a.get("type"))
            .and_then(|t| t.as_str());
        // 🔴 2026-09-26：这里以前是 `.map(|s| if s == "VEC4" { 4 } else { 3 }).unwrap_or(3)`
        // —— **任何**别的 type（`VEC2` / `MAT4` / 拼错的名字 / 字段缺失）都按 **3 分量**读，
        // 与上面 `componentType` 那处 `_ => (4, 1.0)` 完全同形：读出来的仍是合法浮点数
        // ⇒ 不崩、不报错，顶点色静静错位（纯平着色下不像几何错位那样刺眼）。
        // glTF 2.0 只允许 COLOR_0 是 `VEC3` / `VEC4` ⇒ **读不了就明说读不了**。
        // 判据 = `glb_unknown_colour_layout_is_an_error_that_names_itself`。
        let ty = match ty {
            Some("VEC3") => 3,
            Some("VEC4") => 4,
            other => {
                return Err(format!(
                    "GLB COLOR_0 的 type 不支持: {}（只允许 VEC3 / VEC4）",
                    other.unwrap_or("缺失")
                ));
            }
        };
        col_stride = ty;
        read_acc(json, bin, ci as usize, ty)
            .map_err(|e| format!("GLB COLOR_0: {e}"))?
    } else {
        Vec::new()
    };
    if pos.is_empty() {
        return Err("GLB primitive 缺少 POSITION".into());
    }
    // 无索引图元（glTF 允许）按顺序生成索引，而不是去读 accessor 0
    let ind = match prim.get("indices").and_then(|i| i.as_f64()) {
        Some(i) => read_acc(json, bin, i as usize, 1)?,
        None => (0..pos.len() / 3).map(|i| i as f32).collect(),
    };
    let base = *vert_offset;
    for i in 0..pos.len() / 3 {
        let n = if i * 3 + 2 < nrm.len() { [nrm[i * 3], nrm[i * 3 + 1], nrm[i * 3 + 2]] } else { [0.0, 1.0, 0.0] };
        let t = if i * 2 + 1 < uv.len() { [uv[i * 2], uv[i * 2 + 1]] } else { [0.0, 0.0] };
        // 逐顶点颜色：COLOR_0 烘焙色优先，其次材质基色
        let c = if col_stride >= 3 && (i + 1) * col_stride <= colv.len() {
            [colv[i * col_stride], colv[i * col_stride + 1], colv[i * col_stride + 2]]
        } else {
            base_color
        };
        out.verts.push([
            pos[i * 3], pos[i * 3 + 1], pos[i * 3 + 2],
            n[0], n[1], n[2],
            t[0], t[1],
            c[0], c[1], c[2],
        ]);
    }
    // 🔴 2026-09-26（模糊测试发现）：**越界索引必须在这里就被拒**。
    //
    // 索引越界在 GPU 上是**顶点抓取越界**：不报 VUID、不 panic，只是整台设备消失
    // —— 与 `gun_glb_indices_all_in_range` 是同一条失效模式，但那条只覆盖"入库的枪"，
    // 而 `read_acc` 面对的是**任意资产**（损坏的文件、从网上下来的模型）。
    // 修前实测：把某个索引改成 `0xFFFFFFFF`，`parse_glb` 照样返回 Ok。
    // 判据 = `glb_rejects_out_of_range_indices` +
    // `glb_parser_never_panics_on_mutated_bytes_and_keeps_indices_in_range`。
    let vert_count = (pos.len() / 3) as f32;
    for v in &ind {
        if !(*v >= 0.0 && *v < vert_count) {
            return Err(format!(
                "GLB 索引越界：索引 {v} 超出本 primitive 的 {} 个顶点（越界索引 = GPU 顶点抓取越界 = 设备消失）",
                pos.len() / 3
            ));
        }
        out.indices.push((*v as u32) + base);
    }
    out.base_color = base_color;
    *vert_offset += (pos.len() / 3) as u32;
    Ok(())
}


#[cfg(test)]
mod tests {
    /// 🔴 包围盒必须**逐轴**取极值：手算一组刻意不对称的顶点，三条轴的下界/上界都要对上。
    ///
    /// 反向验证：把 `hi[k] = hi[k].max(...)` 写成 `hi[k] = v[k]` ⇒ 只剩最后一个顶点，红。
    #[test]
    fn mesh_bounds_matches_hand_computed_extents() {
        // 每顶点 11 个分量：pos(3) normal(3) uv(2) color(3)
        let mk = |x: f32, y: f32, z: f32| [x, y, z, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0];
        let mesh = ImportedMesh {
            verts: vec![
                mk(-1.0, 0.0, 2.0),
                mk(3.0, -2.0, 0.5),
                mk(0.5, 4.0, -1.5),
            ],
            indices: vec![],
            base_color: [1.0, 1.0, 1.0],
        };
        let (lo, hi) = mesh_bounds(&mesh).expect("有顶点");
        assert_eq!(lo, [-1.0, -2.0, -1.5], "下界取各轴最小值");
        assert_eq!(hi, [3.0, 4.0, 2.0], "上界取各轴最大值");

        // 空网格 ⇒ None（不是 0 尺寸的盒子：那会让实例化出一个看不见的点）
        let empty = ImportedMesh {
            verts: vec![],
            indices: vec![],
            base_color: [1.0, 1.0, 1.0],
        };
        assert!(mesh_bounds(&empty).is_none());
    }


    use super::*;
    #[test]
    fn glb_baked_color_and_index() {
        let p = "assets/guns/ak12_baked.glb";
        if std::path::Path::new(p).exists() {
            let m = parse_glb(&std::fs::read(p).unwrap()).unwrap();
            assert!(m.verts[0][8] < 0.5, "首网格顶点色应深色, 实际 {:?}", &m.verts[0][8..11]);
            let max_idx = m.indices.iter().take(1000).copied().max().unwrap_or(0);
            assert!(max_idx < m.verts.len() as u32, "首索引越界 {}", max_idx);
        }
    }

    #[test]
    fn glb_parses_real_ak12() {
        let p = "assets/guns/ak12_baked.glb";
        if std::path::Path::new(p).exists() {
            let bytes = std::fs::read(p).unwrap();
            let m = parse_glb(&bytes).unwrap();
            assert!(m.verts.len() > 1000);
            // 顶点色应为烘焙的深色（0.05-0.35），不是白色
            let c0 = &m.verts[0][8..11];
            assert!(
                c0[0] < 0.5 && c0[1] < 0.5 && c0[2] < 0.5,
                "烘焙顶点色应深色，实际 {:?}",
                c0
            );
        }
    }

    #[test]
    fn glb_parses_real_ak12_orig() {
        let p = "assets/guns/ak12.glb";
        if std::path::Path::new(p).exists() {
            let bytes = std::fs::read(p).unwrap();
            let m = parse_glb(&bytes).unwrap();
            assert!(m.verts.len() > 1000, "AK12 顶点应上千，实际 {}", m.verts.len());
            assert!(m.indices.len() >= m.verts.len());
        }
    }

    /// 拼一个最小合法 GLB（JSON chunk + BIN chunk），供解析器做无磁盘依赖的回归测试

    /// 🔴 **`count` 离奇时必须在分配【之前】就报错**，不许先按它去要内存。
    ///
    /// 存在理由（2026-10-15，外部复核指出第 6 条，已对着代码确认）：
    /// `read_acc` 原来是 `let mut out = Vec::with_capacity(count * comps);`
    /// 写在 `if b + step > bin.len()` **之前**，而 `count` 直接来自**不可信的 JSON**
    /// ⇒ 畸形 GLB 里写 `"count": 2000000000` 就会先按几十亿元素请求内存
    /// （**OOM abort / capacity overflow panic**），**而越界检查根本轮不到执行**。
    ///
    /// 🔴 **实测把影响面缩小了一档（如实记录）**：本机（Linux，默认
    /// `vm.overcommit_memory=0`）上 `Vec::with_capacity(24GB)` **不会**失败 ——
    /// 地址空间是超额分配的、内存按需提交，而循环第一轮就撞上越界检查退出
    /// ⇒ 实际报的是 `GLB accessor 越界`，**fail-closed 本来就成立**。
    /// 但在 **Windows / `overcommit_memory=2`** 下，这一句会**直接 abort**
    /// （不可捕获、无法降级），而那是本仓的主要目标平台之一。
    ///
    /// ⇒ 所以这条修复的定位是**加固 + 让报错点名真因**，不是"修一个正在流血的 bug"。
    ///
    /// ⚠️ 判据的关键是**断言"报错点名 count"，而不是"没崩"**：
    /// 无预检时它返回的是一句 `accessor 越界`（原因说不清），
    /// 有预检时点名 `count 超出…上界`。
    #[test]
    fn absurd_accessor_count_is_rejected_before_allocating() {
        // 一个只有 12 字节 BIN 的 GLB（3 个 f32），却声明 count = 20 亿
        let json = r#"{"asset":{"version":"2.0"},
            "buffers":[{"byteLength":12}],
            "bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":12}],
            "accessors":[{"bufferView":0,"componentType":5126,"count":2000000000,"type":"VEC3"}],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}]}"#;
        let bin = vec![0u8; 12];
        let glb = build_glb(json, &bin);
        let e = super::parse_glb(&glb)
            .err()
            .expect("离奇的 count 必须返回 Err —— 若这里 panic/abort，说明分配发生在验界之前");
        assert!(
            e.contains("2000000000") || e.contains("count"),
            "错误信息应当点出是 `count` 越界（而不是报一句与原因无关的越界）；实得: {e}"
        );

        // 正对照：正常的 count 必须照常解析成功（别把合法的资产也挡了）
        let ok_json = r#"{"asset":{"version":"2.0"},
            "buffers":[{"byteLength":12}],
            "bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":12}],
            "accessors":[{"bufferView":0,"componentType":5126,"count":1,"type":"VEC3"}],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}]}"#;
        assert!(
            super::parse_glb(&build_glb(ok_json, &bin)).is_ok(),
            "合法的单元素 accessor 被误挡了 —— 上界取得太紧"
        );
    }

    fn build_glb(json: &str, bin: &[u8]) -> Vec<u8> {
        let mut jb = json.as_bytes().to_vec();
        while jb.len() % 4 != 0 {
            jb.push(b' ');
        }
        let mut bb = bin.to_vec();
        while bb.len() % 4 != 0 {
            bb.push(0);
        }
        let total = 12 + 8 + jb.len() + 8 + bb.len();
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(&[0x67, 0x6C, 0x54, 0x46]); // "glTF"
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&(total as u32).to_le_bytes());
        out.extend_from_slice(&(jb.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x4E4F534Au32.to_le_bytes()); // "JSON"
        out.extend_from_slice(&jb);
        out.extend_from_slice(&(bb.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x004E4942u32.to_le_bytes()); // "BIN\0"
        out.extend_from_slice(&bb);
        out
    }

    /// 3 顶点三角形，POSITION/NORMAL/UV 固定，只有 COLOR_0 的 type 与 componentType 变
    fn glb_bin(colour: &[u8]) -> Vec<u8> {
        let mut b: Vec<u8> = Vec::new();
        for v in [[0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            for f in v {
                b.extend_from_slice(&f.to_le_bytes());
            }
        }
        for _ in 0..3 {
            for f in [0f32, 0.0, 1.0] {
                b.extend_from_slice(&f.to_le_bytes());
            }
        }
        for _ in 0..3 {
            for f in [0.25f32, 0.75] {
                b.extend_from_slice(&f.to_le_bytes());
            }
        }
        b.extend_from_slice(colour);
        for i in 0..3u32 {
            b.extend_from_slice(&i.to_le_bytes());
        }
        b
    }

    fn glb_json(colour_accessor: &str, colour_off: usize, colour_len: usize,
                idx_off: usize) -> String {
        // 单行：仓库自带的极简 JSON 解析器对结构位置上的换行不宽容，测试夹具没必要踩这个
        format!(
            "{{\"asset\":{{\"version\":\"2.0\"}},\"scene\":0,\"scenes\":[{{\"nodes\":[0]}}],\
            \"nodes\":[{{\"mesh\":0}}],\"meshes\":[{{\"primitives\":[{{\"attributes\":\
            {{\"POSITION\":0,\"NORMAL\":1,\"TEXCOORD_0\":2,\"COLOR_0\":3}},\"indices\":4}}]}}],\
            \"accessors\":[{{\"bufferView\":0,\"componentType\":5126,\"count\":3,\"type\":\"VEC3\"}},\
            {{\"bufferView\":1,\"componentType\":5126,\"count\":3,\"type\":\"VEC3\"}},\
            {{\"bufferView\":2,\"componentType\":5126,\"count\":3,\"type\":\"VEC2\"}},\
            {colour_accessor},\
            {{\"bufferView\":4,\"componentType\":5125,\"count\":3,\"type\":\"SCALAR\"}}],\
            \"bufferViews\":[{{\"buffer\":0,\"byteOffset\":0,\"byteLength\":36,\"target\":34962}},\
            {{\"buffer\":0,\"byteOffset\":36,\"byteLength\":36,\"target\":34962}},\
            {{\"buffer\":0,\"byteOffset\":72,\"byteLength\":24,\"target\":34962}},\
            {{\"buffer\":0,\"byteOffset\":{colour_off},\"byteLength\":{colour_len},\"target\":34962}},\
            {{\"buffer\":0,\"byteOffset\":{idx_off},\"byteLength\":12,\"target\":34963}}]}}"
        )
    }

    /// 🔴 畸形 GLB 的 `baseColorFactor` 短数组**不许 panic**（2026-10-19 外部复核指出）：
    /// `"baseColorFactor": [1.0]` 会让旧实现的 `c[1]`/`c[2]` 越界 —— 一个合法 JSON token
    /// 就能把进程打死。修好后应回退默认色、正常解析。
    #[test]
    fn glb_short_base_color_factor_does_not_panic() {
        let mut col = Vec::new();
        for c in [[1u8, 1, 1, 1], [2, 2, 2, 2], [3, 3, 3, 3]] {
            col.extend_from_slice(&c);
        }
        let mut bin = glb_bin(&col);
        while bin.len() % 4 != 0 { bin.push(0); }
        let colour_off = 96usize;
        let colour_len = 12usize;
        let idx_off = colour_off + colour_len;
        let base = glb_json(
            "{\"bufferView\":3,\"componentType\":5121,\"count\":3,\"type\":\"VEC4\"}",
            colour_off, colour_len, idx_off);
        // 给 primitive 挂 material 0，并把材质写成**长度 1** 的 baseColorFactor
        let json = base
            .replace("\"primitives\":[{\"attributes\"", "\"primitives\":[{\"material\":0,\"attributes\"")
            .replacen("]}}", "],\"materials\":[{\"pbrMetallicRoughness\":{\"baseColorFactor\":[0.5]}}]}}", 1);
        let bytes = build_glb(&json, &bin);
        let mesh = parse_glb(&bytes).expect("短 baseColorFactor 应回退默认色，而不是 panic");
        assert_eq!(mesh.verts.len(), 3, "几何仍应正常读出");
    }

    /// 🔴 畸形 GLB 的 `byteOffset`/`byteStride` 不许静默回绕（2026-10-19 外部复核指出）：
    /// `f64 as usize` 是**饱和**转换，`1e20` → 天文数字 ⇒ 旧实现 `off + …` 在 debug 下
    /// 溢出 panic、在 release 下回绕后**绕过越界检查**读出垃圾。修好后应报错。
    #[test]
    fn glb_huge_or_negative_byte_offset_is_an_error() {
        for lit in ["99999999999999999999", "-8"] {
            let json = glb_json(
                "{\"bufferView\":3,\"componentType\":5121,\"count\":3,\"type\":\"VEC4\"}",
                96, 12, 108)
                .replace(
                    "{\"bufferView\":0,\"componentType\":5126,\"count\":3,\"type\":\"VEC3\"}",
                    &format!("{{\"bufferView\":0,\"byteOffset\":{lit},\"componentType\":5126,\"count\":3,\"type\":\"VEC3\"}}"),
                );
            let mut bin = glb_bin(&[]);
            while bin.len() % 4 != 0 { bin.push(0); }
            let bytes = build_glb(&json, &bin);
            let err = parse_glb(&bytes)
                .err()
                .unwrap_or_else(|| panic!("byteOffset = {lit} 必须报错，不能静默回绕读垃圾"));
            assert!(
                err.contains("非法") || err.contains("越界") || err.contains("溢出"),
                "错误信息要点明偏移非法，实际: {err}"
            );
        }
    }

    /// Blender 5.x 导出的 COLOR_0 是 VEC4 + UNSIGNED_SHORT + normalized：必须除以 65535，
    /// 否则 albedo 拿到 0..65535 的原值。
    #[test]
    fn glb_color_u16_normalized_is_scaled() {
        let mut col = Vec::new();
        for c in [[4u16, 2u16, 1u16, 3u16], [8, 4, 2, 1], [16, 8, 4, 2]] {
            for v in c {
                col.extend_from_slice(&v.to_le_bytes());
            }
        }
        let json = glb_json(
            r#"{"bufferView":3,"componentType":5123,"count":3,"type":"VEC4","normalized":true}"#,
            96, 24, 120,
        );
        let m = parse_glb(&build_glb(&json, &glb_bin(&col))).unwrap();
        assert_eq!(m.verts.len(), 3);
        let want = [[4u32, 2, 1], [8, 4, 2], [16, 8, 4]];
        for (vi, v) in m.verts.iter().enumerate() {
            for k in 0..3 {
                let got = v[8 + k];
                let exp = want[vi][k] as f32 / 65535.0;
                assert!((got - exp).abs() < 1e-4,
                    "顶点 {vi} 通道 {k} 应归一化为 {exp}，实际 {got}");
            }
        }
    }

    /// VEC3 颜色必须按 stride 3 寻址：旧实现写死 4，第三个顶点会越界并静默退回材质基色。
    #[test]
    fn glb_color_vec3_addresses_by_three() {
        let mut col = Vec::new();
        for c in [[0.5f32, 0.25, 0.125], [0.75, 0.5, 0.25], [1.0, 0.0625, 0.5]] {
            for v in c {
                col.extend_from_slice(&v.to_le_bytes());
            }
        }
        let json = glb_json(
            r#"{"bufferView":3,"componentType":5126,"count":3,"type":"VEC3"}"#,
            96, 36, 132,
        );
        let m = parse_glb(&build_glb(&json, &glb_bin(&col))).unwrap();
        let last = &m.verts[2][8..11];
        assert!((last[0] - 1.0).abs() < 1e-6 && (last[1] - 0.0625).abs() < 1e-6
                && (last[2] - 0.5).abs() < 1e-6,
            "VEC3 第三个顶点色应按 stride 3 读到，实际 {last:?}");
    }

    /// 真实资产回归：Blender headless 导出的整套 props 必须能被本解析器吃下，且
    /// 顶点色落在 0..=1（u16 归一化没生效时会直接溢出到几万）、原点在底面（y 不为负太多）。
    #[test]
    fn glb_prop_kit_loads_with_valid_range() {
        let dir = std::path::Path::new("assets/props");
        if !dir.is_dir() {
            return; // 资产未生成时不失败（与仓库既有 glb_* 测试一致的容错风格）
        }
        let mut checked = 0usize;
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("glb"))
            .collect();
        entries.sort();
        for path in entries {
            let bytes = std::fs::read(&path).unwrap();
            let m = parse_glb(&bytes)
                .unwrap_or_else(|e| panic!("{} 解析失败: {e}", path.display()));
            assert!(m.verts.len() > 24, "{} 顶点过少 {}", path.display(), m.verts.len());
            assert_eq!(m.indices.len() % 3, 0, "{} 索引不是三角形", path.display());
            let max_idx = *m.indices.iter().max().unwrap_or(&0);
            assert!(max_idx < m.verts.len() as u32,
                "{} 索引越界 {max_idx} >= {}", path.display(), m.verts.len());
            let mut lo = [f32::MAX; 3];
            let mut hi = [f32::MIN; 3];
            let mut clo = f32::MAX;
            let mut chi = f32::MIN;
            for v in &m.verts {
                for k in 0..3 {
                    lo[k] = lo[k].min(v[k]);
                    hi[k] = hi[k].max(v[k]);
                }
                for k in 0..3 {
                    clo = clo.min(v[8 + k]);
                    chi = chi.max(v[8 + k]);
                }
            }
            assert!(clo >= 0.0 && chi <= 1.001,
                "{} 顶点色超出 0..=1（[{clo}, {chi}]）——normalized 分量没换算",
                path.display());
            // 顶点色全同值只有在**没有贴图**时才算缺陷（2026-10-30）：
            // 走 albedo 图集的道具（GLB 里带 TEXCOORD_0 + `prop_atlas_tex`）本来就靠贴图，
            // 顶点色退化成单一色调是设计如此。判据改成"要么顶点色有变化，要么带 UV"。
            if chi <= clo {
                let raw = std::fs::read(&path).expect("读 GLB");
                let has_uv = raw.windows(11).any(|w| w == b"TEXCOORD_0\"")
                    || raw.windows(11).any(|w| w == b"TEXCOORD_0:");
                assert!(
                    has_uv,
                    "{} 顶点色全同值且没有 TEXCOORD_0：既没颜色也没 UV，COLOR_0 可能没读到",
                    path.display()
                );
            }
            assert!(lo[1] > -1.0,
                "{} 原点不在底面（min.y={}）", path.display(), lo[1]);
            assert!(hi[1] < 40.0,
                "{} 高度异常（max.y={}），单位应为米", path.display(), hi[1]);
            checked += 1;
        }
        assert!(checked > 0, "assets/props 下没有 GLB");
    }

    /// 多个 accessor 挤在同一个 bufferView 里时，必须按 `accessor.byteOffset` 分开读。
    /// ak12.glb 的 NORMAL 之所以被读成 POSITION，就是这个字段根本没被读。
    #[test]
    fn glb_honours_accessor_byte_offset_within_shared_buffer_view() {
        // 一个 bufferView 装下 POSITION(36B) + NORMAL(36B)
        let mut bin: Vec<u8> = Vec::new();
        for v in [[0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            for f in v {
                bin.extend_from_slice(&f.to_le_bytes());
            }
        }
        for _ in 0..3 {
            for f in [0f32, 0.0, 1.0] {
                bin.extend_from_slice(&f.to_le_bytes());
            }
        }
        for _ in 0..3 {
            for f in [0.25f32, 0.75] {
                bin.extend_from_slice(&f.to_le_bytes());
            }
        }
        for i in 0..3u32 {
            bin.extend_from_slice(&i.to_le_bytes());
        }
        let json = r#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],
"nodes":[{"mesh":0}],"meshes":[{"primitives":[{"attributes":
{"POSITION":0,"NORMAL":1,"TEXCOORD_0":2},"indices":3}]}],
"accessors":[
{"bufferView":0,"byteOffset":0,"componentType":5126,"count":3,"type":"VEC3"},
{"bufferView":0,"byteOffset":36,"componentType":5126,"count":3,"type":"VEC3"},
{"bufferView":0,"byteOffset":72,"componentType":5126,"count":3,"type":"VEC2"},
{"bufferView":0,"byteOffset":96,"componentType":5125,"count":3,"type":"SCALAR"}],
"bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":108,"target":34962}]}"#;
        let m = parse_glb(&build_glb(json, &bin)).unwrap();
        assert_eq!(m.verts.len(), 3);
        // pos[0] = (0,0,0)，nrm[0] 必须是 (0,0,1) 而不是位置副本
        assert_eq!(&m.verts[0][..3], &[0.0, 0.0, 0.0]);
        assert_eq!(&m.verts[0][3..6], &[0.0, 0.0, 1.0], "NORMAL 被读成了 POSITION");
        assert_eq!(&m.verts[2][3..6], &[0.0, 0.0, 1.0]);
        assert_eq!(&m.verts[0][6..8], &[0.25, 0.75], "UV 偏移没算对");
    }

    /// 缺 NORMAL / TEXCOORD_0 / indices 时不得别名到 accessor 0（那会把位置当法线）。
    #[test]
    fn glb_missing_attributes_do_not_alias_accessor_zero() {
        let mut bin: Vec<u8> = Vec::new();
        for v in [[1f32, 2.0, 3.0], [4.0, 5.0, 6.0], [7.0, 8.0, 9.0]] {
            for f in v {
                bin.extend_from_slice(&f.to_le_bytes());
            }
        }
        let json = r#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],
"nodes":[{"mesh":0}],"meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
"accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}],
"bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":36,"target":34962}]}"#;
        let m = parse_glb(&build_glb(json, &bin)).unwrap();
        assert_eq!(m.verts.len(), 3);
        // 法线缺失 → 安全默认 (0,1,0)，绝不能是位置 (1,2,3)
        assert_eq!(&m.verts[0][3..6], &[0.0, 1.0, 0.0], "缺 NORMAL 时别名到了 accessor 0");
        assert_eq!(&m.verts[0][6..8], &[0.0, 0.0], "缺 UV 时别名到了 accessor 0");
        // 无索引图元应按顺序生成索引，而不是把位置当索引读
        assert_eq!(m.indices, vec![0, 1, 2], "缺 indices 时应生成顺序索引");
    }

    /// 交错缓冲（`bufferViews[].byteStride`）必须按 stride 跳顶点，不能按分量紧挨着读。
    ///
    /// 这是上一条测试的**上一层**：`accessor.byteOffset` 修好之后，"一个 bufferView 里
    /// POSITION/NORMAL/UV 交错排布"仍然会被读错，而且**读出来的每个数都是合法浮点数** ——
    /// 不崩、不报错、几何静静变成乱麻（`tools/glb_survey.py` 早就会报这件事，但它是离线工具）。
    ///
    /// 造法：一个顶点占 32 字节 = pos(12) + nrm(12) + uv(8)，三个顶点交错排布。
    #[test]
    fn glb_honours_buffer_view_byte_stride() {
        // 逐顶点交错：pos.xyz | nrm.xyz | uv.xy
        let verts: [[f32; 8]; 3] = [
            [0.0, 0.0, 0.0, /**/ 0.0, 0.0, 1.0, /**/ 0.25, 0.75],
            [1.0, 0.0, 0.0, /**/ 0.0, 1.0, 0.0, /**/ 0.50, 0.50],
            [0.0, 1.0, 0.0, /**/ 1.0, 0.0, 0.0, /**/ 0.10, 0.20],
        ];
        let mut bin: Vec<u8> = Vec::new();
        for v in verts {
            for f in v {
                bin.extend_from_slice(&f.to_le_bytes());
            }
        }
        let json = r#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],
"nodes":[{"mesh":0}],"meshes":[{"primitives":[{"attributes":
{"POSITION":0,"NORMAL":1,"TEXCOORD_0":2}}]}],
"accessors":[
{"bufferView":0,"byteOffset":0,"componentType":5126,"count":3,"type":"VEC3"},
{"bufferView":0,"byteOffset":12,"componentType":5126,"count":3,"type":"VEC3"},
{"bufferView":0,"byteOffset":24,"componentType":5126,"count":3,"type":"VEC2"}],
"bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":96,"byteStride":32,"target":34962}]}"#;
        let m = parse_glb(&build_glb(json, &bin)).unwrap();
        assert_eq!(m.verts.len(), 3);
        // 逐顶点核对：位置/法线/UV 三者都要来自**同一个顶点**，而不是被 stride 串位
        for (i, want) in verts.iter().enumerate() {
            assert_eq!(&m.verts[i][..3], &want[0..3], "顶点 {i} 位置错");
            assert_eq!(&m.verts[i][3..6], &want[3..6], "顶点 {i} 法线错（stride 没生效？）");
            assert_eq!(&m.verts[i][6..8], &want[6..8], "顶点 {i} UV 错（stride 没生效？）");
        }
        // 若无 stride 支持，第 1 个顶点的法线会读到 pos[2] 附近的值而不是 (0,0,1)
        assert_ne!(&m.verts[0][3..6], &m.verts[1][..3], "法线读成了下一个顶点的位置");
    }

    /// 🔴 判据：**读不了的 `componentType` 必须报错，而且要说得出是它**。
    ///
    /// 旧写法是 `_ => (4, 1.0)`：任何未知类型（例如 5124 INT）都按 4 字节浮点读。
    /// 4 字节整数当 f32 读出来**仍然是合法浮点数** —— 与上面 `byteOffset` / `byteStride`
    /// 两处是同一个形状：不崩、不报错，几何静静变成一团乱麻。
    /// 更早一层还有 `attr()` 的 `unwrap_or_default()`：accessor 读失败会被吞成"空"，
    /// 于是错误信息变成"缺少 POSITION"（把人指向错误的方向）。
    #[test]
    fn glb_unknown_component_type_is_an_error_that_names_itself() {
        let bin: Vec<u8> = (0..36u8).collect();
        let json = r#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0}],"meshes":[{"primitives":[{"attributes":{"POSITION":0,"NORMAL":1,"TEXCOORD_0":2}}]}],"accessors":[{"bufferView":0,"byteOffset":0,"componentType":5124,"count":3,"type":"VEC3"},{"bufferView":0,"byteOffset":0,"componentType":5126,"count":3,"type":"VEC3"},{"bufferView":0,"byteOffset":0,"componentType":5126,"count":3,"type":"VEC2"}],"bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":36,"target":34962}]}"#;
        let err = parse_glb(&build_glb(json, &bin))
            .err()
            .expect("未知 componentType 必须被拒（否则是静默错几何）");
        assert!(
            err.contains("componentType"),
            "错误信息必须点出 componentType，实际: {err}"
        );
        assert!(
            !err.contains("缺少 POSITION"),
            "读不了的 accessor 不能被吞成\"属性缺失\"（那会把人指向错方向），实际: {err}"
        );
    }

    /// 同一形状的第二面：**NORMAL 的 accessor 读不了也不能静默回退**。
    ///
    /// 现在 `nrm` 短了会按 (0,1,0) 兜底（那是为"属性本来就没导出"设计的），
    /// 于是一个坏 accessor 会伪装成"这个模型没有法线"，纯平着色看不出异常。
    #[test]
    fn glb_broken_normal_accessor_is_not_silently_dropped() {
        let bin: Vec<u8> = (0..36u8).collect();
        let json = r#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0}],"meshes":[{"primitives":[{"attributes":{"POSITION":0,"NORMAL":1}}]}],"accessors":[{"bufferView":0,"byteOffset":0,"componentType":5126,"count":3,"type":"VEC3"},{"bufferView":0,"byteOffset":0,"componentType":5124,"count":3,"type":"VEC3"}],"bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":36,"target":34962}]}"#;
        let err = parse_glb(&build_glb(json, &bin))
            .err()
            .expect("坏掉的 NORMAL accessor 必须被拒，不能静默当成\"没有法线\"");
        assert!(err.contains("NORMAL"), "错误信息要点出是哪个属性，实际: {err}");
    }

    /// 同一形状的**第三面**：`COLOR_0` 的 `type` 以前是 `.map(|s| if s == "VEC4" { 4 } else { 3 })`
    /// —— 任何别的 type（`VEC2` / `MAT4` / 拼错的名字 / 字段缺失）都按 **3 分量**读。
    ///
    /// 与 `componentType` `_ => (4, 1.0)` 完全同形：读出来的**仍是合法浮点数** ⇒
    /// 不崩、不报错，顶点色静静错位（颜色错位在纯平着色下不像几何错位那么刺眼）。
    /// glTF 2.0 只允许 COLOR_0 是 `VEC3` / `VEC4` ⇒ 读不了就明说读不了。
    #[test]
    fn glb_unknown_colour_layout_is_an_error_that_names_itself() {
        let colour: Vec<u8> = (0..24u8).collect();     // 3 × VEC2
        let json = glb_json(
            r#"{"bufferView":3,"componentType":5126,"count":3,"type":"VEC2"}"#,
            120, 24, 144,
        );
        let err = parse_glb(&build_glb(&json, &glb_bin(&colour)))
            .err()
            .expect("COLOR_0 的 type 不合法必须被拒（否则是静默错色）");
        assert!(err.contains("COLOR_0"), "错误信息要点出是哪个属性，实际: {err}");
        assert!(err.contains("VEC2"), "错误信息要点出实际的 type，实际: {err}");
    }

    /// 同一形状的**第四面**：`count` 与 `componentType` 是 glTF accessor 的**必填字段**，
    /// 而它们以前都带 `unwrap_or(0.0)` / `unwrap_or(5126.0)` 兜底：
    /// - `count` 缺失 ⇒ 读回 **0 个元素** ⇒ POSITION 变空 ⇒ 报"缺少 POSITION"
    ///   （把"accessor 坏了"说成"模型没导出位置"，把人指向错方向）；
    /// - `componentType` 缺失 ⇒ **按 FLOAT 读**（与今天修的 VEC2/未知 type 同一类静默错读）。
    /// 判据 = 这两条测试（缺字段必须报错，且错误信息点名字段）。
    #[test]
    fn glb_accessor_missing_count_is_an_error_that_names_the_field() {
        let bin: Vec<u8> = (0..36u8).collect();
        let json = r#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0}],"meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],"accessors":[{"bufferView":0,"componentType":5126,"type":"VEC3"}],"bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":36,"target":34962}]}"#;
        let err = parse_glb(&build_glb(json, &bin))
            .err()
            .expect("accessor 缺 count 必须报错，不能读成 0 个元素");
        assert!(err.contains("count"), "错误信息必须点名 count，实际: {err}");
        assert!(
            !err.contains("缺少 POSITION"),
            "不能把坏 accessor 说成\"模型没有位置\"（会把人指向错方向），实际: {err}"
        );
    }

    #[test]
    fn glb_accessor_missing_component_type_is_an_error_that_names_the_field() {
        let bin: Vec<u8> = (0..36u8).collect();
        let json = r#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0}],"meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],"accessors":[{"bufferView":0,"count":3,"type":"VEC3"}],"bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":36,"target":34962}]}"#;
        let err = parse_glb(&build_glb(json, &bin))
            .err()
            .expect("accessor 缺 componentType 必须报错，不能默认按 FLOAT 读");
        assert!(
            err.contains("componentType"),
            "错误信息必须点名 componentType，实际: {err}"
        );
    }

    /// 🔴 判据：**越界索引必须在解析阶段就被拒**（模糊测试发现，2026-09-26）。
    ///
    /// 索引越界在 GPU 上是**顶点抓取越界**：不报 VUID、不 panic，只是整台设备消失 ——
    /// 与 `gun_glb_indices_all_in_range` 同一条失效模式，但那条只覆盖"入库的枪"，
    /// 而 `parse_glb` 面对的是**任意资产**（损坏的文件、下载来的模型）。
    /// 修前：把某个索引改成 `0xFFFFFFFF`，`parse_glb` **照样返回 Ok**
    /// （`read_acc` 把 5125 读成 f32 后直接 `as u32` 拼进 `indices`）。
    #[test]
    fn glb_rejects_out_of_range_indices() {
        let colour: Vec<u8> = (0..24u8).collect();
        let mut bytes = build_glb(
            &glb_json(
                r#"{"bufferView":3,"componentType":5123,"count":3,"type":"VEC4","normalized":true}"#,
                96, 24, 120,
            ),
            &glb_bin(&colour),
        );
        assert!(parse_glb(&bytes).is_ok(), "基线 GLB 必须能解析");
        // 索引在 GLB 末尾：3 × u32；把第一个改成 0xFFFFFFFF
        let n = bytes.len();
        bytes[n - 12..n - 8].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        let err = parse_glb(&bytes)
            .err()
            .expect("越界索引必须被拒（否则 GPU 顶点抓取越界 ⇒ 设备消失）");
        assert!(err.contains("索引"), "错误信息要点出是索引问题，实际: {err}");
        assert!(err.contains("越界"), "错误信息要点出越界，实际: {err}");
    }

    /// 🔴 判据：**外部 GLB 是二进制且不可信——畸形字节不许 panic，且"被接受"就必须安全**。
    ///
    /// 今天在 `read_acc` 里连修了四处（`byteStride` / 未知 `componentType` / `COLOR_0` 的 `type` /
    /// 必填字段兜底），它们的共同点是"坏资产读出来的**仍是合法浮点数**" ⇒ 不崩不报、几何全乱。
    /// 所以这里不只查 panic，还查一条**引擎真正依赖的硬不变式**：
    /// **解析成功 ⇒ 索引必须全部落在顶点数以内**（越界索引 = GPU 顶点抓取越界 = 设备消失，
    /// 与 `gun_glb_indices_all_in_range` 同一条。那条只覆盖"入库的枪"，这条覆盖"任意畸形输入"）。
    ///
    /// 变异按字节做（GLB 是二进制）：四成只动 BIN 块（数据区，多数仍应解析成功）、
    /// 两成动 JSON 块、两成按长度截断、两成破坏 GLB 头。自检（教训 27）：必须有一部分仍解析成功。
    #[test]
    fn glb_parser_never_panics_on_mutated_bytes_and_keeps_indices_in_range() {
        let colour: Vec<u8> = (0..24u8).collect();
        let base = build_glb(
            &glb_json(
                r#"{"bufferView":3,"componentType":5123,"count":3,"type":"VEC4","normalized":true}"#,
                96, 24, 120,
            ),
            &glb_bin(&colour),
        );
        assert!(parse_glb(&base).is_ok(), "基线 GLB 必须能解析（否则这条测试测的不是解析器）");
        let mut seed: u32 = 0x5EED_1234;
        let mut next = move || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            seed
        };
        // JSON 块之后的偏移 = 数据区；12 字节 GLB 头 + 8 字节块头 + JSON 长度
        let json_len = u32::from_le_bytes([base[12], base[13], base[14], base[15]]) as usize;
        let bin_start = 12 + 8 + json_len + 8;
        let mut ok_count = 0usize;
        for i in 0..3000 {
            let mut buf = base.clone();
            match next() % 10 {
                0..=3 => {
                    if bin_start < buf.len() {
                        let at = bin_start + (next() as usize) % (buf.len() - bin_start);
                        buf[at] = (next() >> 24) as u8;
                    }
                }
                4..=5 => {
                    let at = 12 + (next() as usize) % json_len.max(1);
                    buf[at] = (next() >> 24) as u8;
                }
                6..=7 => {
                    let cut = (next() as usize) % buf.len();
                    buf.truncate(cut);
                }
                8 => {
                    let at = (next() as usize) % 12.min(buf.len()).max(1);
                    buf[at] = (next() >> 24) as u8;
                }
                _ => {
                    buf.push((next() >> 24) as u8);
                }
            }
            if let Ok(m) = parse_glb(&buf) {
                ok_count += 1;
                assert!(
                    m.indices.iter().all(|&ix| (ix as usize) < m.verts.len()),
                    "第 {i} 条变异 GLB 被接受，却带着越界索引（顶点 {} / 最大索引 {:?}）",
                    m.verts.len(),
                    m.indices.iter().max()
                );
            }
        }
        println!("glb fuzz: {ok_count}/3000 条变异资产仍可解析（其余带信息拒绝，全程无 panic）");
        assert!(
            ok_count >= 50,
            "3000 条里只解出 {ok_count} 条 ⇒ 测试没走到解析层"
        );
    }

    /// 🔴 第 27 批（E3 资产管线；未结案 #4）：GLB `byteStride` 敌意值必须 fail-closed，
    /// 交错布局照旧精确；`assets::read_acc` 与 `skin::read_acc_f32` 共用同一份布局校验。
    ///
    /// 1) 正对照：stride=16 的两个 VEC3 顶点，第二顶点从字节 16 起（12..16 是填充 99.0）；
    /// 2) 非法 byteStride（0/1/2/3/6/13/255/256/508/-4/1e20）→ Err 且点名 byteStride；
    /// 3) 4 的倍数但小于元素大小（4/8 < 12）→ Err 点名 byteStride/小于；
    /// 4) accessor 范围超出 bufferView.byteLength → Err 点名越界（跨界读邻块同样是合法浮点数）；
    /// 5) bufferView 虚报长度 > BIN → Err 越界；
    /// 6) bufferView 缺 byteLength → Err 点名 byteLength；
    /// 7) skin::read_acc_f32 对非法 stride / 越界同样拒绝，合法布局仍能读。
    ///
    /// 反向验证：把 `assets.rs` 里 `if !(4..=252).contains(&st) || st % 4 != 0 { // byte_stride_spec_range`
    /// 改成 `if false { // byte_stride_spec_range` ⇒ 0/1/2/3/6/13 被当 stride 照读，本判据红。
    #[test]
    fn glb_hostile_byte_stride_rejected_and_interleaved_layout_exact() {
        let make = |view_len: usize, stride: &str, bin_size: usize| -> Vec<u8> {
            let json = format!(
                "{{\"asset\":{{\"version\":\"2.0\"}},\"scene\":0,\"scenes\":[{{\"nodes\":[0]}}],\
                 \"nodes\":[{{\"mesh\":0}}],\"meshes\":[{{\"primitives\":[{{\"attributes\":{{\"POSITION\":0}}}}]}}],\
                 \"accessors\":[{{\"bufferView\":0,\"componentType\":5126,\"count\":2,\"type\":\"VEC3\"}}],\
                 \"bufferViews\":[{{\"buffer\":0,\"byteOffset\":0,\"byteLength\":{view_len}{stride}}}]}}"
            );
            build_glb(&json, &vec![0u8; bin_size])
        };
        // 1) 正对照：stride 16 交错，跳过 12..16 的填充
        let mut bin = vec![0u8; 64];
        for (i, v) in [1.0f32, 2.0, 3.0].iter().enumerate() {
            bin[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        bin[12..16].copy_from_slice(&99.0f32.to_le_bytes());
        for (i, v) in [4.0f32, 5.0, 6.0].iter().enumerate() {
            bin[16 + i * 4..20 + i * 4].copy_from_slice(&v.to_le_bytes());
        }
        let json = "{\"asset\":{\"version\":\"2.0\"},\"scene\":0,\"scenes\":[{\"nodes\":[0]}],\
            \"nodes\":[{\"mesh\":0}],\"meshes\":[{\"primitives\":[{\"attributes\":{\"POSITION\":0}}]}],\
            \"accessors\":[{\"bufferView\":0,\"componentType\":5126,\"count\":2,\"type\":\"VEC3\"}],\
            \"bufferViews\":[{\"buffer\":0,\"byteOffset\":0,\"byteLength\":64,\"byteStride\":16}]}";
        let m = parse_glb(&build_glb(json, &bin)).expect("stride=16 正对照应解析成功");
        assert_eq!(m.verts.len(), 2);
        assert_eq!(&m.verts[0][..3], &[1.0f32, 2.0, 3.0][..]);
        assert_eq!(
            &m.verts[1][..3],
            &[4.0f32, 5.0, 6.0][..],
            "第二顶点应跳过填充从字节 16 读"
        );
        // 2) 非法 stride 值
        for bad in [
            "0", "1", "2", "3", "6", "13", "255", "256", "508", "-4", "99999999999999999999",
        ] {
            let err = parse_glb(&make(64, &format!(",\"byteStride\":{bad}"), 64))
                .err()
                .unwrap_or_else(|| panic!("byteStride={bad} 必须被拒（不是静默按密集/错位读）"));
            assert!(err.contains("byteStride"), "要指明 byteStride（{bad}），实得: {err}");
        }
        // 3) 4 的倍数但小于元素大小 12
        for bad in ["4", "8"] {
            let err = parse_glb(&make(64, &format!(",\"byteStride\":{bad}"), 64))
                .err()
                .unwrap_or_else(|| panic!("byteStride={bad} < 12 必须被拒"));
            assert!(err.contains("byteStride") && err.contains("小于"), "{err}");
        }
        // 4) 超出 bufferView.byteLength（2 顶点 stride 16 需 28 字节 > 24）
        let err = parse_glb(&make(24, ",\"byteStride\":16", 64))
            .err()
            .expect("超出 bufferView.byteLength 必须被拒");
        assert!(err.contains("byteLength") && err.contains("越界"), "{err}");
        // 5) bufferView 虚报长度 > BIN
        let err = parse_glb(&make(64, ",\"byteStride\":16", 20))
            .err()
            .expect("超出 BIN 必须被拒");
        assert!(err.contains("越界"), "{err}");
        // 6) 缺 byteLength
        let json6 = "{\"asset\":{\"version\":\"2.0\"},\"scene\":0,\"scenes\":[{\"nodes\":[0]}],\
            \"nodes\":[{\"mesh\":0}],\"meshes\":[{\"primitives\":[{\"attributes\":{\"POSITION\":0}}]}],\
            \"accessors\":[{\"bufferView\":0,\"componentType\":5126,\"count\":2,\"type\":\"VEC3\"}],\
            \"bufferViews\":[{\"buffer\":0,\"byteOffset\":0}]}";
        let err = parse_glb(&build_glb(json6, &vec![0u8; 64]))
            .err()
            .expect("缺 byteLength 必须被拒");
        assert!(err.contains("byteLength"), "{err}");
        // 7) skin 读取器共用同一份校验
        let jbad = crate::llm_cmd::parse_json_fn(
            "{\"accessors\":[{\"bufferView\":0,\"componentType\":5126,\"count\":2,\"type\":\"VEC3\"}],\
             \"bufferViews\":[{\"buffer\":0,\"byteOffset\":0,\"byteLength\":64,\"byteStride\":2}]}",
        )
        .unwrap();
        let err = crate::engine::skin::read_acc_f32(&jbad, &vec![0u8; 64], 0, 3)
            .expect_err("skin 读取器也必须拒绝 stride=2");
        assert!(err.contains("byteStride"), "{err}");
        let jover = crate::llm_cmd::parse_json_fn(
            "{\"accessors\":[{\"bufferView\":0,\"componentType\":5126,\"count\":4,\"type\":\"VEC3\"}],\
             \"bufferViews\":[{\"buffer\":0,\"byteOffset\":0,\"byteLength\":36}]}",
        )
        .unwrap();
        let err = crate::engine::skin::read_acc_f32(&jover, &vec![0u8; 64], 0, 3)
            .expect_err("skin 读取器也必须拒绝越出 bufferView 的 accessor");
        assert!(err.contains("越界"), "{err}");
        let jok = crate::llm_cmd::parse_json_fn(
            "{\"accessors\":[{\"bufferView\":0,\"componentType\":5126,\"count\":3,\"type\":\"VEC3\"}],\
             \"bufferViews\":[{\"buffer\":0,\"byteOffset\":0,\"byteLength\":36}]}",
        )
        .unwrap();
        assert_eq!(
            crate::engine::skin::read_acc_f32(&jok, &vec![0u8; 36], 0, 3)
                .unwrap()
                .len(),
            9
        );
    }

}

