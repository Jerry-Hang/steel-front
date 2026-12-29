// 由 renderer.rs 按主题拆出（纯移动：块内容逐字节一致，判据 tools/refactor_move_check.py）。
// 唯一改动是自扫源码那几处 include_str! 的相对路径（多一层目录）。
// 这些模块仍是 `renderer` 的后代 ⇒ 照旧看得见 Renderer 的私有字段与文件作用域私有项；
// `use super::*;` 把上一层的名字转发下来，子模块里的 `use super::*;` 因此仍解析到 renderer。
use super::*;

#[cfg(test)]
mod marker_scale_tests {
    use super::*;
    use crate::engine::geom::Shape;

    /// 端到端不变式：**画出来的尺寸逐轴恒等于碰撞 AABB**。
    ///
    /// 存在理由：`for_obstacle` 此前对三个轴一律写 `2*half`，而模板是 ±1 的立方体/球、
    /// r=1 的圆柱 ⇒ 全城 1700 多个程序化构件画成设计尺寸的 **2 倍**（灌木球 φ2.86 画成
    /// φ5.7、路缘石 0.55 宽画成 1.1 m 矮墙、柱头 φ0.92 画成 φ1.84 的悬空圆盘），并且
    /// 玩家能站进"看得见的那半个盒子"里 = 穿模。它存活了三周，因为**圆柱的高度恰好是对的**
    /// （模板 y 已是 ±0.5），"部分正确"让每次目视核对都能找到一条反例说服自己。
    ///
    /// 这条测试按形状逐轴验，任何一侧（模板 or 缩放推导）单独改动都会让它红。
    #[test]
    fn marker_visible_size_matches_aabb() {
        for shape in [
            Shape::Legacy,
            Shape::Cylinder,
            Shape::Sphere,
            Shape::Authored,
        ] {
            let ob = MapObstacle::new(ObstacleKind::Block, 1.0, -2.0, 0.35, 0.6)
                .shaped(0.5, 1.25, Some([0.5, 0.5, 0.5]))
                .geom(shape);
            let m = WorldMarker::for_obstacle(&ob);
            // 模型 = T × S ⇒ 三个基向量的模长就是逐轴缩放
            let scale = [
                m.model.x_axis.length(),
                m.model.y_axis.length(),
                m.model.z_axis.length(),
            ];
            let half = [ob.half_w, ob.half_h, ob.half_d];
            for axis in 0..3 {
                let drawn = scale[axis] * shape.template_half_extent(axis) * 2.0;
                let want = half[axis] * 2.0;
                assert!(
                    (drawn - want).abs() < 1e-5,
                    "{shape:?} 轴 {axis}：画出来 {drawn} m，碰撞 AABB 是 {want} m —— \
                     可见尺寸与碰撞盒不一致（判据见 geom::Shape::template_half_extent）"
                );
            }
            // 盒心必须原样落在障碍中心，不得被缩放带偏
            let t = m.model.w_axis.truncate();
            assert_eq!([t.x, t.y, t.z], [ob.x, ob.y, ob.z]);
        }
    }

    /// 缩放必须是**纯对角**的：模板按轴归一后若还带旋转/剪切，光照法线（屏幕导数重建）
    /// 与阴影深度都会错，而且绕序判定不再成立。
    #[test]
    fn marker_model_is_pure_translation_and_scale() {
        let ob = MapObstacle::new(ObstacleKind::Building, 3.0, -7.0, 1.5, 2.25).geom(Shape::Cylinder);
        let m = WorldMarker::for_obstacle(&ob).model;
        for (i, col) in [m.x_axis, m.y_axis, m.z_axis, m.w_axis].iter().enumerate() {
            for j in 0..3 {
                if i == j || (i == 3 && j != 3) {
                    continue;
                }
                let v = [col.x, col.y, col.z][j];
                assert_eq!(v, 0.0, "模型矩阵第 {i} 列第 {j} 行应为 0，实际 {v}");
            }
        }
    }
}

// ============================================================
// 实例槽位布局单元测试
// ============================================================

#[cfg(test)]
    /// 士兵实例在顶点着色器中的 `flat_flag` 必须保持为 `Shape::Authored`（`1.25`）且不被后续槽位判断覆盖。
    ///
    /// 背景：士兵使用 `SOLDIER_INSTANCE_BASE`（83011..83779）走传统实例管线，`parts.rs` 的
    /// `set_npc_visuals` 与 `set_dead_bodies` 为其传入 `tint.w = 6.0`（`Shape::Authored`）。
    /// 顶点着色器按求值顺序先按槽位设基准值，再对 `tint.w ∈ (5.5, 6.5)` 设 `flat_flag = 1.25`
    /// 与 `authored_mesh = true`，随后只对 `83009` 枪槽与 `EMISSIVE_INSTANCE_BASE..+64` 做覆盖，
    /// 最后对 `authored_mesh` 固定 `fade = 1.0`。若在 `authored_mesh` 之后追加士兵槽位覆盖，
    /// 会把士兵打回非 authored 区间而误触发片元程序化效果。
    ///
    /// 反向验证：在 `build.rs` 的 `if (instance_index == 83009u) {` 前插入 `if (instance_index >= 83011u) { output.flat_flag = 1.05; } ` ⇒ 红。
    #[test]
    fn soldier_authored_flag_is_never_overwritten_in_vertex_shader() {
        use std::collections::HashMap;

        #[derive(Clone, Debug, PartialEq)]
        enum FadeState {
            Const(f32),
            DistanceFade,
        }

        #[derive(Clone, Debug)]
        enum Stmt {
            Simple(String),
            IfChain(Vec<(Option<String>, Vec<Stmt>)>),
        }

        struct VsEvalState {
            authored_mesh: bool,
            flat_flag: Option<f32>,
            fade: Option<FadeState>,
        }

        fn extract_wgsl<'a>(build_src: &'a str, name: &str) -> &'a str {
            let marker = format!("const {name}: &str = r#\"");
            let start = build_src
                .find(&marker)
                .unwrap_or_else(|| panic!("missing {name} in build.rs"))
                + marker.len();
            let rest = &build_src[start..];
            let end = rest
                .find("\"#;")
                .unwrap_or_else(|| panic!("unterminated {name} in build.rs"));
            &rest[..end]
        }

        fn strip_comments(src: &str, preserve_strings: bool) -> String {
            let bytes = src.as_bytes();
            let mut out = String::with_capacity(src.len());
            let mut i = 0;
            let mut in_str = false;
            while i < bytes.len() {
                if preserve_strings && in_str {
                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                        out.push(bytes[i] as char);
                        out.push(bytes[i + 1] as char);
                        i += 2;
                        continue;
                    }
                    if bytes[i] == b'"' {
                        in_str = false;
                    }
                    let ch = src[i..].chars().next().unwrap();
                    out.push(ch);
                    i += ch.len_utf8();
                    continue;
                }
                if preserve_strings && bytes[i] == b'"' {
                    in_str = true;
                    out.push('"');
                    i += 1;
                    continue;
                }
                if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
                    i += 2;
                    while i < bytes.len() && bytes[i] != b'\n' {
                        i += 1;
                    }
                    continue;
                }
                if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                    i += 2;
                    while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                        i += 1;
                    }
                    i = (i + 2).min(bytes.len());
                    continue;
                }
                let ch = src[i..].chars().next().unwrap();
                out.push(ch);
                i += ch.len_utf8();
            }
            out
        }

        fn eval_u32_expr(expr: &str, consts: &HashMap<String, u32>) -> Result<u32, String> {
            let mut total: u64 = 0;
            for part in expr.split('+') {
                let tok = part.trim();
                if tok.is_empty() {
                    return Err(format!("empty u32 term in `{expr}`"));
                }
                if let Some(&v) = consts.get(tok) {
                    total += v as u64;
                } else {
                    let num_str = tok.strip_suffix('u').unwrap_or(tok);
                    let v: u32 = num_str
                        .parse()
                        .map_err(|_| format!("unrecognized u32 term `{tok}` in `{expr}`"))?;
                    total += v as u64;
                }
            }
            u32::try_from(total).map_err(|_| format!("u32 overflow in `{expr}`"))
        }

        fn parse_u32_consts(wgsl: &str) -> HashMap<String, u32> {
            let mut map = HashMap::new();
            for line in wgsl.lines() {
                let l = line.trim();
                let Some(rest) = l.strip_prefix("const ") else {
                    continue;
                };
                let Some((lhs, rhs)) = rest.split_once('=') else {
                    continue;
                };
                let Some((name, ty)) = lhs.split_once(':') else {
                    continue;
                };
                if ty.trim() != "u32" {
                    continue;
                }
                let expr = rhs.trim().trim_end_matches(';').trim();
                if let Ok(val) = eval_u32_expr(expr, &map) {
                    map.insert(name.trim().to_string(), val);
                }
            }
            map
        }

        fn extract_balanced(src: &str, open: u8, close: u8) -> (usize, usize) {
            let bytes = src.as_bytes();
            let start = bytes
                .iter()
                .position(|&b| b == open)
                .unwrap_or_else(|| panic!("missing `{}`", open as char));
            let mut depth = 0usize;
            for (idx, &b) in bytes.iter().enumerate().skip(start) {
                if b == open {
                    depth += 1;
                } else if b == close {
                    depth -= 1;
                    if depth == 0 {
                        return (start, idx);
                    }
                }
            }
            panic!("unbalanced delimiter `{}`", open as char);
        }

        fn extract_fn_body<'a>(src: &'a str, fn_name: &str) -> &'a str {
            let sig = format!("fn {fn_name}(");
            let pos = src
                .find(&sig)
                .unwrap_or_else(|| panic!("missing function {fn_name}"));
            let (_, paren_end) = extract_balanced(&src[pos..], b'(', b')');
            let after_params = &src[pos + paren_end + 1..];
            let (brace_open, brace_close) = extract_balanced(after_params, b'{', b'}');
            &after_params[brace_open + 1..brace_close]
        }

        fn starts_kw(s: &str, kw: &str) -> bool {
            let Some(rest) = s.strip_prefix(kw) else {
                return false;
            };
            rest.is_empty()
                || !rest
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
        }

        fn parse_stmts(mut s: &str) -> Vec<Stmt> {
            let mut out = Vec::new();
            loop {
                s = s.trim_start();
                if s.is_empty() {
                    break;
                }
                if starts_kw(s, "if") {
                    let mut branches = Vec::new();
                    let mut cur = s;
                    loop {
                        cur = cur.trim_start();
                        if starts_kw(cur, "if") {
                            cur = cur[2..].trim_start();
                            let (po, pc) = extract_balanced(cur, b'(', b')');
                            let cond = cur[po + 1..pc].trim().to_string();
                            cur = cur[pc + 1..].trim_start();
                            let (bo, bc) = extract_balanced(cur, b'{', b'}');
                            let body = parse_stmts(&cur[bo + 1..bc]);
                            branches.push((Some(cond), body));
                            cur = cur[bc + 1..].trim_start();
                            if starts_kw(cur, "else") {
                                cur = cur[4..].trim_start();
                                if starts_kw(cur, "if") {
                                    continue;
                                }
                                let (ebo, ebc) = extract_balanced(cur, b'{', b'}');
                                let ebody = parse_stmts(&cur[ebo + 1..ebc]);
                                branches.push((None, ebody));
                                cur = &cur[ebc + 1..];
                            }
                            break;
                        }
                        panic!("expected if in branch chain");
                    }
                    out.push(Stmt::IfChain(branches));
                    s = cur;
                    continue;
                }
                let bytes = s.as_bytes();
                let mut depth_brace = 0usize;
                let mut semi = None;
                for (i, &b) in bytes.iter().enumerate() {
                    match b {
                        b'{' => depth_brace += 1,
                        b'}' => {
                            if depth_brace > 0 {
                                depth_brace -= 1;
                            }
                        }
                        b';' if depth_brace == 0 => {
                            semi = Some(i);
                            break;
                        }
                        _ => {}
                    }
                }
                if let Some(end) = semi {
                    let stmt_txt = s[..end].trim().to_string();
                    if (stmt_txt.contains('{'))
                        && (stmt_txt.contains("flat_flag")
                            || stmt_txt.contains("authored_mesh")
                            || stmt_txt.contains("output.fade"))
                    {
                        panic!("unsupported block statement mutating tracked state: {stmt_txt}");
                    }
                    out.push(Stmt::Simple(stmt_txt));
                    s = &s[end + 1..];
                } else {
                    let rem = s.trim();
                    if rem.contains("flat_flag")
                        || rem.contains("authored_mesh")
                        || rem.contains("output.fade")
                    {
                        panic!("unhandled trailing statement: {rem}");
                    }
                    break;
                }
            }
            out
        }

        fn mentions_tracked(stmt: &Stmt) -> bool {
            let has_kw = |t: &str| {
                t.contains("flat_flag") || t.contains("authored_mesh") || t.contains("output.fade")
            };
            match stmt {
                Stmt::Simple(s) => has_kw(s),
                Stmt::IfChain(bs) => bs.iter().any(|(c, body)| {
                    c.as_deref().is_some_and(has_kw) || body.iter().any(mentions_tracked)
                }),
            }
        }

        fn strip_outer_parens(mut s: &str) -> &str {
            loop {
                s = s.trim();
                if !(s.starts_with('(') && s.ends_with(')')) {
                    return s;
                }
                let bytes = s.as_bytes();
                let mut depth = 0usize;
                let mut wraps_all = true;
                for (i, &b) in bytes.iter().enumerate() {
                    if b == b'(' {
                        depth += 1;
                    } else if b == b')' {
                        depth -= 1;
                        if depth == 0 && i + 1 < bytes.len() {
                            wraps_all = false;
                            break;
                        }
                    }
                }
                if wraps_all {
                    s = &s[1..s.len() - 1];
                } else {
                    return s;
                }
            }
        }

        fn split_top_level<'a>(s: &'a str, op: &str) -> Option<Vec<&'a str>> {
            let bytes = s.as_bytes();
            let opb = op.as_bytes();
            let mut parts = Vec::new();
            let mut depth = 0usize;
            let mut last = 0usize;
            let mut i = 0usize;
            while i < bytes.len() {
                match bytes[i] {
                    b'(' => depth += 1,
                    b')' => depth = depth.saturating_sub(1),
                    _ if depth == 0 && bytes[i..].starts_with(opb) => {
                        parts.push(&s[last..i]);
                        i += opb.len();
                        last = i;
                        continue;
                    }
                    _ => {}
                }
                i += 1;
            }
            if parts.is_empty() {
                None
            } else {
                parts.push(&s[last..]);
                Some(parts)
            }
        }

        fn eval_cond(
            cond: &str,
            idx: u32,
            tint_w: f32,
            authored_mesh: bool,
            consts: &HashMap<String, u32>,
        ) -> Result<bool, String> {
            let c = strip_outer_parens(cond);
            if let Some(parts) = split_top_level(c, "||") {
                for p in parts {
                    if eval_cond(p, idx, tint_w, authored_mesh, consts)? {
                        return Ok(true);
                    }
                }
                return Ok(false);
            }
            if let Some(parts) = split_top_level(c, "&&") {
                for p in parts {
                    if !eval_cond(p, idx, tint_w, authored_mesh, consts)? {
                        return Ok(false);
                    }
                }
                return Ok(true);
            }
            if let Some(rest) = c.strip_prefix('!') {
                return Ok(!eval_cond(rest, idx, tint_w, authored_mesh, consts)?);
            }
            if c == "authored_mesh" {
                return Ok(authored_mesh);
            }
            for op in ["==", "!=", ">=", "<=", ">", "<"] {
                if let Some((lhs, rhs)) = c.split_once(op) {
                    let lhs = lhs.trim();
                    let rhs = rhs.trim();
                    if lhs == "instance_index" {
                        let rval = eval_u32_expr(rhs, consts)?;
                        return Ok(match op {
                            "==" => idx == rval,
                            "!=" => idx != rval,
                            ">=" => idx >= rval,
                            "<=" => idx <= rval,
                            ">" => idx > rval,
                            "<" => idx < rval,
                            _ => unreachable!(),
                        });
                    }
                    if lhs == "inst.tint.w" {
                        let rval: f32 = rhs
                            .trim_end_matches('f')
                            .parse()
                            .map_err(|_| format!("bad f32 rhs `{rhs}`"))?;
                        return Ok(match op {
                            "==" => (tint_w - rval).abs() < 1e-6,
                            "!=" => (tint_w - rval).abs() >= 1e-6,
                            ">=" => tint_w >= rval,
                            "<=" => tint_w <= rval,
                            ">" => tint_w > rval,
                            "<" => tint_w < rval,
                            _ => unreachable!(),
                        });
                    }
                    return Err(format!("unsupported comparison `{lhs} {op} {rhs}`"));
                }
            }
            Err(format!("unsupported condition `{c}`"))
        }

        fn run_stmts(
            stmts: &[Stmt],
            idx: u32,
            tint_w: f32,
            consts: &HashMap<String, u32>,
            st: &mut VsEvalState,
        ) {
            for stmt in stmts {
                if !mentions_tracked(stmt) {
                    continue;
                }
                match stmt {
                    Stmt::Simple(s) => {
                        let Some((lhs, rhs)) = s.split_once('=') else {
                            panic!("unexpected non-assignment tracked statement: {s}");
                        };
                        let lhs = lhs.trim();
                        let rhs = rhs.trim();
                        if lhs == "var authored_mesh" || lhs == "authored_mesh" {
                            st.authored_mesh = match rhs {
                                "true" => true,
                                "false" => false,
                                _ => panic!("non-const authored_mesh rhs: {rhs}"),
                            };
                        } else if lhs == "output.flat_flag" {
                            let val: f32 = rhs
                                .trim_end_matches('f')
                                .parse()
                                .unwrap_or_else(|_| panic!("non-const flat_flag rhs: {rhs}"));
                            st.flat_flag = Some(val);
                        } else if lhs == "output.fade" {
                            if rhs.contains("smoothstep") {
                                st.fade = Some(FadeState::DistanceFade);
                            } else {
                                let val: f32 = rhs
                                    .trim_end_matches('f')
                                    .parse()
                                    .unwrap_or_else(|_| panic!("non-const fade rhs: {rhs}"));
                                st.fade = Some(FadeState::Const(val));
                            }
                        } else {
                            panic!("unsupported assignment to tracked state: {s}");
                        }
                    }
                    Stmt::IfChain(branches) => {
                        for (cond_opt, body) in branches {
                            let matched = match cond_opt {
                                Some(cond) => eval_cond(
                                    cond,
                                    idx,
                                    tint_w,
                                    st.authored_mesh,
                                    consts,
                                )
                                .unwrap_or_else(|e| {
                                    panic!("cannot evaluate vs_main condition `{cond}`: {e}")
                                }),
                                None => true,
                            };
                            if matched {
                                run_stmts(body, idx, tint_w, consts, st);
                                break;
                            }
                        }
                    }
                }
            }
        }

        let build = include_str!("../../../build.rs");
        let vs_raw = extract_wgsl(build, "VERTEX_SHADER_WGSL");
        let fs_raw = extract_wgsl(build, "FRAGMENT_SHADER_WGSL");
        let vs = strip_comments(vs_raw, false);
        let fs = strip_comments(fs_raw, false);

        let consts = parse_u32_consts(&vs);
        let emissive_base = *consts
            .get("EMISSIVE_INSTANCE_BASE")
            .expect("missing EMISSIVE_INSTANCE_BASE in VERTEX_SHADER_WGSL");
        assert_eq!(emissive_base, crate::engine::renderer::EMISSIVE_SLOT_BASE);
        assert!(
            crate::engine::renderer::SOLDIER_INSTANCE_BASE
                > crate::engine::renderer::PROP_INSTANCE_INDEX
                && crate::engine::renderer::SOLDIER_INSTANCE_BASE
                    > crate::engine::renderer::GUN_INSTANCE_INDEX
                && crate::engine::renderer::SOLDIER_INSTANCE_BASE >= emissive_base + 64,
            "SOLDIER_INSTANCE_BASE overlaps lower instance slots"
        );

        let vs_body = extract_fn_body(&vs, "vs_main");
        let vs_stmts = parse_stmts(vs_body);

        let authored_line = fs
            .lines()
            .map(str::trim)
            .find(|l| l.starts_with("let authored = input.flat_flag >"))
            .expect("missing fragment authored classification");
        let gt_part = authored_line
            .split("input.flat_flag >")
            .nth(1)
            .and_then(|t| t.split("&&").next())
            .expect("missing lower bound in authored gate");
        let lt_part = authored_line
            .split("input.flat_flag <")
            .nth(1)
            .and_then(|t| t.split(';').next())
            .expect("missing upper bound in authored gate");
        let frag_min: f32 = gt_part.trim().parse().expect("bad authored lower bound");
        let frag_max: f32 = lt_part.trim().parse().expect("bad authored upper bound");

        let eval_vs = |idx: u32, tint_w: f32| {
            let mut st = VsEvalState {
                authored_mesh: false,
                flat_flag: None,
                fade: None,
            };
            run_stmts(&vs_stmts, idx, tint_w, &consts, &mut st);
            st
        };

        fn extract_soldier_tint_w(body: &str, fn_name: &str) -> f32 {
            let push_pos = body
                .find("soldier_parts.push(")
                .unwrap_or_else(|| panic!("missing soldier_parts.push in {fn_name}"));
            let (po, pc) = extract_balanced(&body[push_pos..], b'(', b')');
            let push_arg = &body[push_pos + po..=push_pos + pc];
            let arr_slice = if let Some(tp) = push_arg.find("tint:") {
                let (bo, bc) = extract_balanced(&push_arg[tp..], b'[', b']');
                &push_arg[tp + bo + 1..tp + bc]
            } else {
                assert!(
                    push_arg.contains("tint"),
                    "missing tint field in {fn_name} soldier_parts.push"
                );
                let prefix = &body[..push_pos];
                let let_pos = prefix
                    .rfind("let tint =")
                    .unwrap_or_else(|| panic!("missing `let tint =` before soldier_parts.push in {fn_name}"));
                let (bo, bc) = extract_balanced(&prefix[let_pos..], b'[', b']');
                &prefix[let_pos + bo + 1..let_pos + bc]
            };
            let elems: Vec<&str> = arr_slice
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect();
            assert_eq!(
                elems.len(),
                4,
                "{fn_name} soldier tint must have 4 elements, got {arr_slice}"
            );
            elems[3]
                .parse::<f32>()
                .unwrap_or_else(|_| panic!("{fn_name} soldier tint.w is not numeric: {}", elems[3]))
        }

        let parts = strip_comments(include_str!("parts.rs"), true);
        let live_tint_w = extract_soldier_tint_w(extract_fn_body(&parts, "set_npc_visuals"), "set_npc_visuals");
        let dead_tint_w = extract_soldier_tint_w(extract_fn_body(&parts, "set_dead_bodies"), "set_dead_bodies");

        let base = crate::engine::renderer::SOLDIER_INSTANCE_BASE;
        let last = base + crate::engine::renderer::MAX_SOLDIER_INSTANCES - 1;
        for (kind, tint_w) in [("live", live_tint_w), ("dead", dead_tint_w)] {
            for soldier_slot in [base, base + 1, last] {
                let st = eval_vs(soldier_slot, tint_w);
                let ff = st.flat_flag.expect("soldier slot did not set flat_flag");
                assert!(
                    ff > frag_min && ff < frag_max && (ff - 1.25).abs() < 1e-5,
                    "{kind} soldier slot {soldier_slot} (tint.w={tint_w}) evaluated flat_flag={ff}, expected 1.25 inside authored ({frag_min}..{frag_max})"
                );
                assert_eq!(
                    st.fade,
                    Some(FadeState::Const(1.0)),
                    "{kind} soldier slot {soldier_slot} authored fade must lock to 1.0"
                );
            }
        }

        let unauthored = eval_vs(base, 1.0);
        assert_eq!(unauthored.flat_flag, Some(2.0));
        assert_eq!(unauthored.fade, Some(FadeState::DistanceFade));

        let gun = eval_vs(crate::engine::renderer::GUN_INSTANCE_INDEX, live_tint_w);
        assert_eq!(gun.flat_flag, Some(3.0));
        assert_eq!(gun.fade, Some(FadeState::Const(1.0)));

        let emissive = eval_vs(crate::engine::renderer::EMISSIVE_SLOT_BASE, 0.0);
        assert_eq!(emissive.flat_flag, Some(1.0));
        assert_eq!(emissive.fade, Some(FadeState::Const(2.0)));
    }

mod instance_slot_layout_tests {
    use super::*;

    /// 槽位布局钉死测试。
    ///
    /// `build.rs` 的两段 WGSL（顶点/网格着色器）里，枪模槽是**字面量** `83009u`，
    /// 而它由 `MAX_MARKER_INSTANCES` 推导。历史上这里已经因为"改了容量忘了改字面量"
    /// 出过两次真 bug（枪槽区间覆盖 NPC 圆柱/球体段 → 四肢和头被 z=0 深度覆盖，
    /// 表现为"鬼魂穿模"）。字面量没法被 Rust 类型系统检查，所以用测试兜住：
    /// 改任何一档容量都必须同时改 build.rs 的两处字面量，否则本测试失败。
    ///
    /// `#[allow(clippy::assertions_on_constants)]`：本条测试**全部内容**就是断言常量之间
    /// 的关系，这正是它的价值所在。clippy 那条 lint 针对的是 `assert!(true)` 这类笔误，
    /// 套不到故意钉死布局的回归护栏上——删掉才是丢保护。
    #[test]
    #[allow(clippy::assertions_on_constants)]
    fn gun_slot_layout_is_pinned() {
        assert_eq!(MARKER_SLOT_BASE, 65537, "marker 区起点 = 地形 identity 之后一槽");
        assert_eq!(NPC_SLOT_BASE, 65537 + 8192);
        assert_eq!(NPC_CYL_SLOT_BASE, 73729 + 3072);
        assert_eq!(NPC_SPH_SLOT_BASE, 73729 + 6144);
        assert_eq!(EMISSIVE_SLOT_BASE, 73729 + 9216);
        assert_eq!(
            GUN_INSTANCE_INDEX, 83009,
            "枪槽变了：必须同步改 build.rs 里两处 `== 83009u` 字面量"
        );
        // 枪槽必须紧贴自发光区之后、且落在自发光区间之外，否则会被当成自发光刷白。
        assert_eq!(GUN_INSTANCE_INDEX, EMISSIVE_SLOT_BASE + MAX_EMISSIVE_INSTANCES);
        assert!(
            GUN_INSTANCE_INDEX >= EMISSIVE_SLOT_BASE + 64,
            "枪槽落进自发光区间会被判成 emissive（历史 bug）"
        );
    }

    /// 🔴 `build.rs` 两段 WGSL 里的**槽位常量必须与 Rust 侧逐值相等**，且各自必须恰好两份。
    ///
    /// 存在理由（2026-10-02）：`build.rs` 的 `NPC_INSTANCE_BASE` 那行注释写着
    /// 「改容量必须同步改本行两处副本 + renderer.rs + 枪槽字面量，见 `gun_slot_layout_is_pinned`」——
    /// **但那条测试只比 Rust 常量之间是否自洽，看不见 WGSL 里的字面量**
    /// （build script 与 crate 是两个编译单元，此前没有任何测试读过 `build.rs` 的槽位块）。
    /// 于是「改了 `MAX_MARKER_INSTANCES` 忘了改 WGSL」会**编译通过、测试全绿**，
    /// 而 GPU 侧的 marker 带边界与 CPU 上传错位 ⇒ marker 被当成 NPC/自发光来画。
    /// 这正是 §22.14（PT marker 盒半尺寸）那一族「改了生产者、漏改消费者」的错法形状。
    ///
    /// 自检（教训 27：判据必须能红）：每个名字**必须找到恰好 2 份**——
    /// 解析到 0 份或 1 份都直接红，绝不允许"没解析到"被当成通过。
    #[allow(clippy::assertions_on_constants)]
    #[test]
    fn wgsl_slot_constants_match_the_rust_layout() {
        /// 收集 WGSL 里所有 `const NAME: u32 = EXPR;`，返回 (名字 → 全部副本的 EXPR, 名字 → 求值)。
        /// 🔴 两个坑：① EXPR 可以是 `65536u + 1u`，也可以是 `NPC_INSTANCE_BASE + 3072u` ——
        /// **标识项必须递归查表求值**，只把数字挑出来相加会静默丢掉标识项，
        /// 于是 `NPC_CYL_BASE` 被算成 3072（而不是 76801）；第一版就栽在这里。
        /// ② WGSL 的 `65536u` 带 `u` 后缀，`parse::<u64>()` 会**直接失败** ⇒ 必须先去掉它。
        /// 本地模拟器：`target/parsim.py`（跑一次即可复现下面 6 个期望值）。
        fn wgsl_consts(
            src: &str,
        ) -> (
            std::collections::HashMap<String, Vec<String>>,
            std::collections::HashMap<String, u64>,
        ) {
            let mut exprs: std::collections::HashMap<String, Vec<String>> = Default::default();
            for line in src.lines() {
                let t = line.trim_start();
                let Some(rest) = t.strip_prefix("const ") else { continue };
                let Some(colon) = rest.find(':') else { continue };
                let name = &rest[..colon];
                let Some(after) = rest[colon..].strip_prefix(": u32 = ") else { continue };
                let Some(semi) = after.find(';') else { continue };
                exprs
                    .entry(name.to_string())
                    .or_default()
                    .push(after[..semi].trim().to_string());
            }
            // 迭代求值到不动点（槽位布局是单向依赖，几轮就收敛）。
            let mut values: std::collections::HashMap<String, u64> = Default::default();
            loop {
                let mut progressed = false;
                for (name, es) in &exprs {
                    if values.contains_key(name) {
                        continue;
                    }
                    let mut sum = 0u64;
                    let mut done = true;
                    for term in es[0].split('+') {
                        let token: String = term
                            .chars()
                            .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
                            .collect();
                        if token.is_empty() {
                            done = false;
                            break;
                        }
                        // WGSL 整数字面量的 `u` 后缀：去掉后再解析。
                        let (digits, bare) = match token.strip_suffix('u') {
                            Some(d) if !d.is_empty() && d.chars().all(|c| c.is_ascii_digit()) => {
                                (Some(d), false)
                            }
                            _ => (None, token.chars().all(|c| c.is_ascii_digit())),
                        };
                        if let Some(d) = digits {
                            sum += d.parse::<u64>().unwrap_or(0);
                        } else if bare {
                            sum += token.parse::<u64>().unwrap_or(0);
                        } else if let Some(v) = values.get(&token) {
                            sum += v;
                        } else {
                            done = false;
                            break;
                        }
                    }
                    if done {
                        values.insert(name.clone(), sum);
                        progressed = true;
                    }
                }
                if !progressed {
                    break;
                }
            }
            (exprs, values)
        }

        let build = std::fs::read_to_string("build.rs")
            .expect("读 build.rs 失败（测试工作目录应为仓库根）");
        let (exprs, values) = wgsl_consts(&build);
        let cases: [(&str, u32); 5] = [
            ("MARKER_INSTANCE_BASE", MARKER_SLOT_BASE),
            ("NPC_INSTANCE_BASE", NPC_SLOT_BASE),
            ("NPC_CYL_BASE", NPC_CYL_SLOT_BASE),
            ("NPC_SPH_BASE", NPC_SPH_SLOT_BASE),
            ("EMISSIVE_INSTANCE_BASE", EMISSIVE_SLOT_BASE),
        ];
        for (name, want) in cases {
            let es = exprs.get(name).cloned().unwrap_or_default();
            assert_eq!(
                es.len(),
                2,
                "WGSL `const {}` 应有 2 份声明（顶点段 + mesh 段），实际 {} 份 \
                 ⇒ 有副本被改名/删除/挪走，本测试需同步更新，不要直接放宽断言",
                name,
                es.len()
            );
            assert_eq!(
                es[0], es[1],
                "`{}` 的两份 WGSL 副本表达式不再逐字符相同（{:?} vs {:?}）\
                 ⇒ 顶点段与 mesh 段对槽位带的理解已经分叉",
                name,
                es[0],
                es[1]
            );
            let got = values.get(name).unwrap_or_else(|| {
                panic!("`const {}` 无法求值（表达式引用了表外的名字）⇒ 解析器需更新", name)
            });
            assert_eq!(
                *got,
                want as u64,
                "WGSL `const {}` = {} 与 Rust 侧 {} 不一致 \
                 ⇒ GPU 的槽位带边界与 CPU 上传错位，marker 会被当成 NPC/自发光来画",
                name,
                got,
                want
            );
        }

        // 枪槽在 WGSL 里是**裸字面量**（顶点段 `instance_index == 83009u`、
        // mesh 段 `slot == 83009u`），Rust 侧由 MAX_* 推导 ⇒ 这是最容易漏的一对。
        let gun_literals = build.matches("83009u").count();
        assert_eq!(
            gun_literals, 2,
            "build.rs 里枪槽字面量 `83009u` 应有 2 处（顶点段 + mesh 段），实际 {} 处",
            gun_literals
        );
        assert_eq!(
            GUN_INSTANCE_INDEX, 83_009,
            "Rust 侧 GUN_INSTANCE_INDEX 已变，但 WGSL 里的 `83009u` 是按旧值写死的 \
             ⇒ 改容量必须同时改 build.rs 两处字面量"
        );

        // 地形 identity 槽：Rust 侧没有同名常量（只在注释里提到），所以只钉 WGSL 两份副本同值。
        let terr = exprs.get("TERRAIN_INSTANCE_INDEX").cloned().unwrap_or_default();
        assert_eq!(
            terr.len(),
            2,
            "`TERRAIN_INSTANCE_INDEX` 应有 2 份 WGSL 声明，实际 {} 份",
            terr.len()
        );
        assert_eq!(
            values.get("TERRAIN_INSTANCE_INDEX").copied(),
            Some(65_536),
            "WGSL 的 `TERRAIN_INSTANCE_INDEX` 必须是 65536（shader 硬编码读该槽）"
        );
    }

    /// marker 区不得越界侵占 NPC 区（曾因 1024/3072 写错导致前 2048 个 NPC 盒体被当 marker）。
    #[test]
    fn marker_band_does_not_bleed_into_npc_band() {
        assert_eq!(NPC_SLOT_BASE - MARKER_SLOT_BASE, MAX_MARKER_INSTANCES);
        assert_eq!(EMISSIVE_SLOT_BASE - NPC_SLOT_BASE, MAX_NPC_INSTANCES * 3);
    }
}

// ============================================================
// 地形 LOD 单元测试
// ============================================================

#[cfg(test)]
mod terrain_lod_tests {
    use super::*;

    #[test]
    fn terrain_lod_level_selection_by_distance() {
        // 近距离 → 高级
        assert_eq!(terrain_lod_for_distance(0.0), TerrainLod::High);
        assert_eq!(
            terrain_lod_for_distance(TERRAIN_LOD_HIGH_END - 1.0),
            TerrainLod::High
        );
        // 中距离 → 中级
        assert_eq!(
            terrain_lod_for_distance(TERRAIN_LOD_HIGH_END),
            TerrainLod::Medium
        );
        assert_eq!(
            terrain_lod_for_distance(TERRAIN_LOD_MED_END - 1.0),
            TerrainLod::Medium
        );
        // 远距离 → 低级
        assert_eq!(
            terrain_lod_for_distance(TERRAIN_LOD_MED_END),
            TerrainLod::Low
        );
        assert_eq!(terrain_lod_for_distance(f32::MAX), TerrainLod::Low);
    }

    #[test]
    fn terrain_lod_density_table() {
        // 🔴 2026-09-26：三档密度整体降到 128/64/32 格（间距 4/8/16m）—— 理由与实测见
        // `TERRAIN_LOD_CELLS` 的注释（玩家恒在地图中心 ⇒ 恒选最细一级 ⇒ 为平坦城市铺 131k 三角形）。
        // 高级 129²（128 格，间距 4.0）
        assert_eq!(TerrainLod::High.cells(), 128);
        assert_eq!(TerrainLod::High.verts(), 129);
        assert_eq!(TerrainLod::High.cell_size(), 4.0);
        assert_eq!(TerrainLod::High.index_count(), (128 * 128 * 6) as u32);
        // 中级 65²（64 格，间距 8.0）
        assert_eq!(TerrainLod::Medium.cells(), 64);
        assert_eq!(TerrainLod::Medium.verts(), 65);
        assert_eq!(TerrainLod::Medium.cell_size(), 8.0);
        // 低级 33²（32 格，间距 16.0）
        assert_eq!(TerrainLod::Low.cells(), 32);
        assert_eq!(TerrainLod::Low.verts(), 33);
        assert_eq!(TerrainLod::Low.cell_size(), 16.0);
        assert_eq!(TerrainLod::Low.index_count(), (32 * 32 * 6) as u32);
    }

    #[test]
    fn terrain_lod_blend_morphs_between_levels() {
        // 过渡带端点：blend 0→1，smoothstep 中点 = 0.5
        assert_eq!(terrain_lod_blend(0.0), (TerrainLod::High, 0.0));
        assert_eq!(
            terrain_lod_blend(TERRAIN_LOD_HIGH_MORPH_START),
            (TerrainLod::High, 0.0)
        );
        let mid = (TERRAIN_LOD_HIGH_MORPH_START + TERRAIN_LOD_HIGH_END) * 0.5;
        let (level, blend) = terrain_lod_blend(mid);
        assert_eq!(level, TerrainLod::High);
        assert!((blend - 0.5).abs() < 1e-4, "blend={}", blend);

        // 级别边界：High@blend→1 与 Medium@blend=0 几何重合，无 popping
        let (level, blend) = terrain_lod_blend(TERRAIN_LOD_HIGH_END - 0.5);
        assert_eq!(level, TerrainLod::High);
        assert!(blend > 0.99, "blend={}", blend);
        assert_eq!(
            terrain_lod_blend(TERRAIN_LOD_HIGH_END),
            (TerrainLod::Medium, 0.0)
        );
        assert_eq!(
            terrain_lod_blend(TERRAIN_LOD_HIGH_END + 1.0),
            (TerrainLod::Medium, 0.0)
        );

        let (level, blend) = terrain_lod_blend(TERRAIN_LOD_MED_END - 0.5);
        assert_eq!(level, TerrainLod::Medium);
        assert!(blend > 0.99, "blend={}", blend);
        assert_eq!(
            terrain_lod_blend(TERRAIN_LOD_MED_END),
            (TerrainLod::Low, 1.0)
        );
        assert_eq!(
            terrain_lod_blend(TERRAIN_LOD_MED_END + 1.0),
            (TerrainLod::Low, 1.0)
        );

        // 全距离扫描：级别只前进不后退，同级内 blend 单调不减
        let mut last_blend = -1.0f32;
        let mut last_level = 0usize;
        for i in 0..=1000 {
            let dist = i as f32 * 3.0;
            let (level, blend) = terrain_lod_blend(dist);
            let level_idx = level as usize;
            assert!(level_idx >= last_level, "级别回退 at dist={}", dist);
            if level_idx == last_level {
                assert!(blend + 1e-6 >= last_blend, "blend 回退 at dist={}", dist);
            }
            last_blend = blend;
            last_level = level_idx;
        }
    }

    #[test]
    fn terrain_coarse_height_interpolates_coarse_surface() {
        // 低级网格高度
        let low_cells = TerrainLod::Low.cells();
        let w = low_cells + 1;
        let cell = TerrainLod::Low.cell_size();
        let mut heights = Vec::with_capacity(w * w);
        for iz in 0..w {
            for ix in 0..w {
                let x = -TERRAIN_HALF + ix as f32 * cell;
                let z = -TERRAIN_HALF + iz as f32 * cell;
                heights.push(terrain_height(x, z));
            }
        }

        // 中级网格中与低级网格重合的顶点（ix/iz 均为偶数）：
        // 粗曲面插值必须精确等于该点 terrain_height
        let med_w = TerrainLod::Medium.verts();
        let med_cell = TerrainLod::Medium.cell_size();
        for iz in 0..med_w {
            for ix in 0..med_w {
                if ix % 2 != 0 || iz % 2 != 0 {
                    continue;
                }
                let x = -TERRAIN_HALF + ix as f32 * med_cell;
                let z = -TERRAIN_HALF + iz as f32 * med_cell;
                let interp = terrain_coarse_height(x, z, &heights, low_cells);
                let direct = terrain_height(x, z);
                assert!(
                    (interp - direct).abs() < 1e-4,
                    "({}, {}): interp={} direct={}",
                    x,
                    z,
                    interp,
                    direct
                );
            }
        }

        // 低级 cell 中心位于对角线上：插值 = 两对角角点高度均值（两三角形一致）
        let cx = 3usize;
        let cz = 5usize;
        let x = -TERRAIN_HALF + (cx as f32 + 0.5) * cell;
        let z = -TERRAIN_HALF + (cz as f32 + 0.5) * cell;
        let h00 = heights[cz * w + cx];
        let h11 = heights[(cz + 1) * w + cx + 1];
        let interp = terrain_coarse_height(x, z, &heights, low_cells);
        assert!((interp - (h00 + h11) * 0.5).abs() < 1e-5);
    }
}

// ============================================================
// 程序化地形高度单元测试
// ============================================================

#[cfg(test)]
mod terrain_height_tests {
    use super::*;

    #[test]
    fn terrain_height_deterministic_and_same_source() {
        // 同参数同输入同输出（单测/回放依赖）；terrain_height_at 与 terrain_height 同源
        for &(x, z) in &[
            (0.0, 0.0),
            (30.0, -30.0),
            (120.0, 80.0),
            (150.0, 10.0),
            (-200.0, 250.0),
            (255.0, -255.0),
        ] {
            assert_eq!(terrain_height(x, z), terrain_height(x, z), "({},{})", x, z);
            assert_eq!(
                terrain_height_at(x, z),
                terrain_height(x, z),
                "({},{})",
                x,
                z
            );
        }
    }

    #[test]
    fn terrain_flat_within_central_and_ring_zones() {
        // 中央 60×60（|x|≤30 且 |z|≤30）恒 y=0
        for &x in &[-30.0, -15.0, 0.0, 15.0, 30.0] {
            for &z in &[-30.0, 0.0, 30.0] {
                assert_eq!(terrain_height(x, z), 0.0, "central ({},{})", x, z);
            }
        }
        // 半径 ≤ 140m（覆盖障碍环带 58–130m 与两军接火区）恒 y=0
        for &(x, z) in &[
            (0.0, 140.0),
            (140.0, 0.0),
            (-140.0, 0.0),
            (0.0, -140.0),
            (90.0, 107.0),
            (-90.0, -107.0),
        ] {
            assert_eq!(terrain_height(x, z), 0.0, "ring ({},{})", x, z);
        }
    }

    #[test]
    fn terrain_hills_bounded_varied_and_gentle() {
        // 全图扫描（间距 2m，与 High LOD 网格同采样）：|高度| ≤ 15m、
        // 相邻点高度差 ≤ 0.6m（坡度 ≤ ~17°，平缓，LOD morph 不突兀）
        let mut max_h = 0.0f32;
        let mut ring_max = 0.0f32;
        for iz in 0..=255usize {
            for ix in 0..=255usize {
                let x = -TERRAIN_HALF + ix as f32 * 2.0;
                let z = -TERRAIN_HALF + iz as f32 * 2.0;
                let h = terrain_height(x, z);
                assert!(
                    h.abs() <= TERRAIN_HILL_AMPLITUDE + 1e-6,
                    "|h|={} 超限 at ({},{})",
                    h,
                    x,
                    z
                );
                max_h = max_h.max(h.abs());
                let r = (x * x + z * z).sqrt();
                if r >= 250.0 {
                    ring_max = ring_max.max(h.abs());
                }
                if ix < 255 {
                    let dx = terrain_height(x + 2.0, z) - h;
                    assert!(dx.abs() <= 0.6, "dx={} at ({},{})", dx, x, z);
                }
                if iz < 255 {
                    let dz = terrain_height(x, z + 2.0) - h;
                    assert!(dz.abs() <= 0.6, "dz={} at ({},{})", dz, x, z);
                }
            }
        }
        // 外围确实有起伏（防回退成全平）
        assert!(ring_max > 1.0, "外围丘陵应有起伏，实际 ring_max={}", ring_max);
        assert!(max_h > 1.0, "全图应有非零地形，实际 max_h={}", max_h);
    }
}

// ============================================================
// 画质预设单元测试
// ============================================================

#[cfg(test)]
mod quality_preset_tests {
    use super::*;

    #[test]
    fn quality_medium_matches_existing_constants() {
        // Medium 必须保持当前行为：阈值与现有常量完全一致
        let p = quality_params(QualityPreset::Medium);
        assert_eq!(p.terrain_lod_high_end, TERRAIN_LOD_HIGH_END);
        assert_eq!(p.terrain_lod_med_end, TERRAIN_LOD_MED_END);
        assert_eq!(p.terrain_lod_high_morph_start, TERRAIN_LOD_HIGH_MORPH_START);
        assert_eq!(p.terrain_lod_med_morph_start, TERRAIN_LOD_MED_MORPH_START);
        assert_eq!(p.instance_lod_distance, LOD_DISTANCE);
    }

    #[test]
    fn quality_low_medium_high_ordering() {
        // Low 阈值减小、High 阈值增大
        let low = quality_params(QualityPreset::Low);
        let med = quality_params(QualityPreset::Medium);
        let high = quality_params(QualityPreset::High);
        assert!(low.terrain_lod_high_end < med.terrain_lod_high_end);
        assert!(med.terrain_lod_high_end < high.terrain_lod_high_end);
        assert!(low.terrain_lod_med_end < med.terrain_lod_med_end);
        assert!(med.terrain_lod_med_end < high.terrain_lod_med_end);
        assert!(low.instance_lod_distance < med.instance_lod_distance);
        assert!(med.instance_lod_distance < high.instance_lod_distance);
        // morph 过渡带起点必须小于对应终点
        assert!(low.terrain_lod_high_morph_start < low.terrain_lod_high_end);
        assert!(low.terrain_lod_med_morph_start < low.terrain_lod_med_end);
        assert!(high.terrain_lod_high_morph_start < high.terrain_lod_high_end);
        assert!(high.terrain_lod_med_morph_start < high.terrain_lod_med_end);
    }

    #[test]
    fn quality_preset_default_and_label() {
        assert_eq!(QualityPreset::DEFAULT, QualityPreset::Medium);
        assert_eq!(QualityPreset::Low.label(), "低画质");
        assert_eq!(QualityPreset::Medium.label(), "中画质");
        assert_eq!(QualityPreset::High.label(), "高画质");
    }

    #[test]
    fn terrain_lod_switch_uses_quality_params() {
        // 同一距离下不同画质的 LOD 级别不同：距离 90 时 Low 已降级、Medium/High 仍高级
        let low = quality_params(QualityPreset::Low);
        let med = quality_params(QualityPreset::Medium);
        let high = quality_params(QualityPreset::High);
        assert_eq!(
            terrain_lod_for_distance_with_params(90.0, low),
            TerrainLod::Medium
        );
        assert_eq!(
            terrain_lod_for_distance_with_params(90.0, med),
            TerrainLod::High
        );
        assert_eq!(
            terrain_lod_for_distance_with_params(90.0, high),
            TerrainLod::High
        );
        // 距离 150：Medium 已中级；High 高阈值 145，140 时仍高级、150 时降为中级
        assert_eq!(
            terrain_lod_for_distance_with_params(150.0, med),
            TerrainLod::Medium
        );
        assert_eq!(
            terrain_lod_for_distance_with_params(140.0, high),
            TerrainLod::High
        );
        assert_eq!(
            terrain_lod_for_distance_with_params(150.0, high),
            TerrainLod::Medium
        );
    }
}

// ============================================================
// PNG 截图纯逻辑单元测试
// ============================================================

/// 水平面绕序回归守卫（2026-09-19）。
///
/// 本管线 `FrontFace::CLOCKWISE` + 着色器 Y 翻转：水平面**从上方可见 ⇔ (x,z) 有向面积 > 0**，
/// 以地面 quad 为参照。立方体顶/底面与 mesh 圆柱盖曾按相反约定绕序 ⇒ 顶面从上方恒被
/// 背面剔除，每个 marker 盒子实际是"顶面开口的盒子"：底面埋地的（喷泉池沿/水面、花坛、
/// 路缘石、碑座下两级）从开口露出地面，读作"坑"——追了两天的池子"坑"与柱头"管口"全是它。
/// 悬空盒子的"顶面"其实一直是透过开口看到的**底面**（平着色 + 法线翻向让它无从分辨）。
#[cfg(test)]
mod horizontal_winding_tests {
    use super::{Renderer, GROUND_INDICES, GROUND_VERTS, INDICES, VERTICES};

    /// 三角形在 (x,z) 平面的有向面积（正 = 与地面 quad 同绕序 = 从上方可见）。
    fn area_xz(a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> f32 {
        (b[0] - a[0]) * (c[2] - a[2]) - (b[2] - a[2]) * (c[0] - a[0])
    }

    #[test]
    fn ground_reference_and_cube_horizontal_faces_follow_it() {
        let g = |i: usize| GROUND_VERTS[GROUND_INDICES[i] as usize].pos;
        assert!(
            area_xz(g(0), g(1), g(2)) > 0.0,
            "地面 quad 自身绕序变了 —— 这条守卫失效，按新约定重写"
        );
        let v = |i: usize| VERTICES[INDICES[i] as usize].pos;
        for t in (24..30).step_by(3) {
            assert!(
                area_xz(v(t), v(t + 1), v(t + 2)) > 0.0,
                "立方体顶面 INDICES[{t}..] 与地面反绕 → 从上方被剔除（开口盒 bug 复发）"
            );
        }
        for t in (30..36).step_by(3) {
            assert!(
                area_xz(v(t), v(t + 1), v(t + 2)) < 0.0,
                "立方体底面 INDICES[{t}..] 从上方可见 → 盒子会被看穿"
            );
        }
    }

    #[test]
    fn cylinder_caps_follow_the_ground_winding() {
        let (verts, indices) = Renderer::cylinder_mesh_data();
        let pos = |i: u32| verts[i as usize].pos;
        // 每段 12 个索引：6 侧壁 + 3 上盖 + 3 下盖
        let segs = (indices.len() / 12) as u32;
        for i in 0..segs {
            let t = (i * 12 + 6) as usize;
            assert!(
                area_xz(pos(indices[t]), pos(indices[t + 1]), pos(indices[t + 2])) > 0.0,
                "圆柱上盖第 {i} 片从上方被剔除（柱头会读成管口）"
            );
            let b = (i * 12 + 9) as usize;
            assert!(
                area_xz(pos(indices[b]), pos(indices[b + 1]), pos(indices[b + 2])) < 0.0,
                "圆柱下盖第 {i} 片从上方可见（空心会被看穿）"
            );
        }
    }

    #[test]
    fn mesh_shader_horizontal_winding_matches_cpu() {
        let src = include_str!("../../../build.rs");
        for pat in [
            "vec3<u32>(16u, 18u, 17u), vec3<u32>(16u, 19u, 18u)",
            "vec3<u32>(20u, 22u, 21u), vec3<u32>(20u, 23u, 22u)",
            "vec3<u32>(48u, i + 24u, ((i + 1u) % 24u) + 24u)",
            "vec3<u32>(49u, ((i + 1u) % 24u), i)",
        ] {
            assert!(
                src.contains(pat),
                "mesh 着色的水平面绕序与 CPU 不一致，缺 `{pat}`（两条路径必须同约定）"
            );
        }
    }

    /// 🔴 两条管线的**几何模板必须逐值相同**，且每张表都要"真的被解析到"。
    ///
    /// 存在理由（2026-10-02）：`build.rs` 的 mesh 路径自带一整套 `CUBE_POS/CUBE_TRI/
    /// ICO_POS/SPH_POS/...`，与 CPU 侧 `VERTICES/INDICES`、`cylinder_mesh_data()`
    /// 是**两份独立维护的副本**；原有的 `mesh_shader_horizontal_winding_matches_cpu`
    /// 只做 `src.contains("vec3<u32>(16u, 18u, 17u)")` 这类**子串比对**——
    /// 既不比数值、也只覆盖水平面。改一侧忘改另一侧 ⇒ 回退路径与主路径画的不是同一个东西。
    ///
    /// ⚠ **本测试刻意不断言"绕序朝外"**：
    ///   立方体 4 个侧面原始法线朝外、顶/底两面朝内（`renderer.rs:14664` 自述
    ///   "曾因反绕被上方剔除"，后改用 `xz` 有向面积约定）⇒ 只看立方体，
    ///   "把叉积的 y 分量取负"很像是本引擎的真实规则。**但它对倾斜面无效**：
    ///   拿那条规则判二十面体会得到"8/20 朝内"，而一条**与渲染约定无关**的拓扑判据
    ///   （可定向闭合网格的每条无向边必须被两个三角形**反向**共享）证明
    ///   `ICO_TRI` / `SPH_TRI` 完全可定向且闭合 ⇒ 那个 8/20 是**我的模型错，不是几何错**（§37）。
    ///   ⇒ 在没有一个"差异局部于案发区"的 GPU 实验定死引擎真实前向规则之前，
    ///     任何朝外判据都是猜的；硬写出来只会得到一个要么常红、要么被后人删掉的假守卫。
    ///   另注：立方体**不能**用那条拓扑判据自查——它是"每面 4 个独立顶点"（24 顶点 / 6 面），
    ///     面与面之间没有公共索引边，跑拓扑判据必然得到 24 条"未闭合边"的**假红**。
    ///
    /// 自检（教训 27：判据必须能红）：每张表解析出的三元组数量**必须等于它自己声明的
    /// `array<vec3<T>, N>` 里的 N**；表被改名/解析器坏掉时直接红，
    /// 绝不"没测到就当通过"（§31.6 刚栽过一次）。
    #[test]
    fn procedural_geometry_templates_agree_across_paths() {
        /// 取出 `const NAME: array<vec3<TY>, N> = array<...>( vec3<TY>(a, b, c), ... );`
        /// 里的三元组，连同它声明的 N（用来证明"真的解析到了"）。
        fn table_of(src: &str, name: &str, ty: &str) -> (Vec<[f32; 3]>, usize) {
            let head = format!("const {}:", name);
            let at = src
                .find(&head)
                .unwrap_or_else(|| panic!("build.rs 里找不到表 `{}`（被改名或删了？）", name));
            let close = src[at..]
                .find("\n);")
                .unwrap_or_else(|| panic!("表 `{}` 找不到结尾", name));
            let body = &src[at..at + close];

            // 声明长度：`array<vec3<f32>, 24>` 里的那个 24（注意 `>` 在 `,` **之前**）
            let tag = format!("array<vec3<{}>, ", ty);
            let dpos = body
                .find(&tag)
                .unwrap_or_else(|| panic!("表 `{}` 的声明里没有 `{}`", name, tag));
            let declared: usize = body[dpos + tag.len()..]
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
                .parse()
                .unwrap_or_else(|_| panic!("表 `{}` 声明的长度不是数字", name));

            let marker = format!("vec3<{}>(", ty);
            let mut out: Vec<[f32; 3]> = Vec::new();
            let mut pos = 0usize;
            while let Some(rel) = body[pos..].find(&marker) {
                let s = pos + rel + marker.len();
                let Some(re) = body[s..].find(')') else { break };
                let mut vals = [0f32; 3];
                let mut n = 0usize;
                for part in body[s..s + re].split(',') {
                    let compact: String = part.chars().filter(|c| !c.is_whitespace()).collect();
                    let token = compact.strip_suffix('u').unwrap_or(compact.as_str());
                    let v: f32 = token.parse().unwrap_or_else(|_| {
                        panic!("表 `{}` 有解析不了的三元组 `{:?}`", name, &body[s..s + re])
                    });
                    assert!(n < 3, "表 `{}` 的三元组超过 3 个分量", name);
                    vals[n] = v;
                    n += 1;
                }
                assert_eq!(n, 3, "表 `{}` 有不足 3 分量的三元组", name);
                out.push(vals);
                pos = s + re;
            }
            (out, declared)
        }

        /// 校验一张 (顶点, 索引) 表：索引必须落在顶点范围内、且三角形不退化；
        /// 返回检查过的三角形数（用来证明"真的检查了东西"，而不是解析器空转）。
        fn check_indices(verts: &[[f32; 3]], tris: &[[f32; 3]], label: &str) -> usize {
            for (i, t) in tris.iter().enumerate() {
                let (ia, ib, ic) = (t[0] as usize, t[1] as usize, t[2] as usize);
                assert!(
                    ia < verts.len() && ib < verts.len() && ic < verts.len(),
                    "{} 第 {} 个三角形索引越界：{:?}（顶点数 {}）\
                     ⇒ mesh 路径会读到**从未写过的 vertices 槽位**，画出来就是随机三角形",
                    label,
                    i,
                    t,
                    verts.len()
                );
                assert!(
                    ia != ib && ib != ic && ia != ic,
                    "{} 第 {} 个三角形退化（索引重复）：{:?}",
                    label,
                    i,
                    t
                );
            }
            tris.len()
        }

        let src = include_str!("../../../build.rs");
        let mut checked = 0usize;

        // ---- mesh 主管线的三张闭合模板 ----
        for (pos_name, tri_name, n_pos, n_tri) in [
            ("CUBE_POS", "CUBE_TRI", 24usize, 12usize),
            ("ICO_POS", "ICO_TRI", 12usize, 20usize),
            ("SPH_POS", "SPH_TRI", 42usize, 80usize),
        ] {
            let (verts, declared) = table_of(src, pos_name, "f32");
            assert_eq!(
                verts.len(),
                declared,
                "{} 声明 {} 个顶点，实际解析到 {} 个 ⇒ 解析器或表格式变了",
                pos_name,
                declared,
                verts.len()
            );
            assert_eq!(verts.len(), n_pos, "{} 顶点数应当是 {}", pos_name, n_pos);
            let (tris, declared_t) = table_of(src, tri_name, "u32");
            assert_eq!(
                tris.len(),
                declared_t,
                "{} 声明 {} 个三角形，实际解析到 {} 个",
                tri_name,
                declared_t,
                tris.len()
            );
            assert_eq!(tris.len(), n_tri, "{} 三角形数应当是 {}", tri_name, n_tri);
            checked += check_indices(&verts, &tris, pos_name);
        }

        // ---- CPU 侧立方体：直接用常量，不走文本解析（另一条独立路径）----
        let cpu_verts: Vec<[f32; 3]> = VERTICES.iter().map(|v| v.pos).collect();
        let cpu_tris: Vec<[f32; 3]> = INDICES
            .chunks(3)
            .map(|t| [t[0] as f32, t[1] as f32, t[2] as f32])
            .collect();
        checked += check_indices(&cpu_verts, &cpu_tris, "CPU VERTICES/INDICES");

        // ---- CPU 侧圆柱（含上下盖）：真实数据，不是复制公式 ----
        let (cyl_v, cyl_i) = Renderer::cylinder_mesh_data();
        let cyl_verts: Vec<[f32; 3]> = cyl_v.iter().map(|v| v.pos).collect();
        let cyl_tris: Vec<[f32; 3]> = cyl_i
            .chunks(3)
            .map(|t| [t[0] as f32, t[1] as f32, t[2] as f32])
            .collect();
        checked += check_indices(&cyl_verts, &cyl_tris, "CPU cylinder_mesh_data");

        // ---- 两条管线的立方体模板必须逐值相同，否则回退路径与主路径画的不是同一个东西 ----
        let (mesh_cube, _) = table_of(src, "CUBE_POS", "f32");
        for i in 0..24 {
            assert_eq!(
                mesh_cube[i], cpu_verts[i],
                "CUBE_POS[{}] {:?} 与 CPU VERTICES[{}] {:?} 不一致 \
                 ⇒ 两条管线的盒子不是同一个几何",
                i,
                mesh_cube[i],
                i,
                cpu_verts[i]
            );
        }
        let (mesh_cube_tri, _) = table_of(src, "CUBE_TRI", "u32");
        for i in 0..12 {
            assert_eq!(
                mesh_cube_tri[i], cpu_tris[i],
                "CUBE_TRI[{}] {:?} 与 CPU INDICES 第 {} 个三角形 {:?} 不一致",
                i,
                mesh_cube_tri[i],
                i,
                cpu_tris[i]
            );
        }

        assert!(
            checked >= 200,
            "本测试只检查了 {} 个三角形（应 >= 200）⇒ 解析器或表结构变了，\
             此时'全部通过'可能只是因为**什么都没测到**（§31.6 的教训）",
            checked
        );
    }
}

/// 并行剔除**段数上限**的判据（2026-09-22 复查新增）。
///
/// `cull_and_upload` 的两张前缀和表是栈上定长 `[u32; CULL_MAX_SEGMENTS]`，
/// 段数必须 ≤ 表长。旧写法是裸的 `pool.workers() + 1`，只有一句
/// `debug_assert!(nw <= 64)` 兜着 —— 而 **release 里 `debug_assert` 不存在**
/// ⇒ 64 个 worker 以上的机器（64C/128T 起）每帧 `index out of bounds`。
#[cfg(test)]
mod cull_segment_tests {
    use super::{cull_segment_count, CULL_MAX_SEGMENTS};

    #[test]
    fn segment_count_is_workers_plus_one_within_limit() {
        // 本机这一类（16C 级）与旧公式逐值一致 ⇒ 改动是空操作
        assert_eq!(cull_segment_count(0), 1, "0 个 worker 也要有 1 段（调用线程自己跑）");
        assert_eq!(cull_segment_count(3), 4);
        assert_eq!(cull_segment_count(31), 32);
        // 边界：刚好填满表
        assert_eq!(cull_segment_count(CULL_MAX_SEGMENTS - 1), CULL_MAX_SEGMENTS);
        // 🔴 这一条是"修之前会红"的判据：旧公式在这里给 65 / 1001
        assert_eq!(cull_segment_count(CULL_MAX_SEGMENTS), CULL_MAX_SEGMENTS);
        assert_eq!(cull_segment_count(1000), CULL_MAX_SEGMENTS);
    }

    /// 上限本身：低于 64 只会让"每核一段"的机器少用几个核（慢一点，结果不变），
    /// 但不该被顺手调小 —— 顺带锁住它的量级。
    #[test]
    fn limit_covers_common_topologies() {
        assert!(
            CULL_MAX_SEGMENTS >= 64,
            "段数上限被调小了：常见 32C64T 拓扑会退化成段数不足（只是少并行，不会算错）"
        );
    }
}



/// 🔴 `build.rs` 里有两份 `struct VertexOutput`：一份在 `VERTEX_SHADER_WGSL`、一份在
/// `FRAGMENT_SHADER_WGSL`。**两个 WGSL 字符串是分别编译的模块**，各自需要完整声明，
/// 所以这一对**必须逐字段一致**。
///
/// 存在理由（2026-10-11）：加运动向量时只改了顶点那份，片元那份漏了 —— 而 naga
/// **只在某一边真的被读取时才报**（`input.mv` 用得上就报，用不上就一路绿）。
/// 那正是本仓最反对的"判据看着在读、其实没覆盖"形态。
///
/// 判据 = 把两个字符串里的声明抽出来**做字符串比较**（去掉空白与注释），
/// 不一致就红。改任何一边都必须同步改另一边。
#[test]
fn vertex_output_declarations_match() {
    let build = std::fs::read_to_string("build.rs")
        .expect("读 build.rs 失败（测试工作目录应为仓库根）");

    fn extract<'a>(src: &'a str, const_name: &str) -> String {
        let start = src
            .find(const_name)
            .unwrap_or_else(|| panic!("build.rs 里找不到 {const_name}"));
        let body = &src[start..];
        let at = body
            .find("struct VertexOutput {")
            .unwrap_or_else(|| panic!("{const_name} 里找不到 struct VertexOutput"));
        let body = &body[at..];
        let end = body.find('}').expect("VertexOutput 没有闭合大括号");
        // 只留 @location/@builtin 行，去掉空白与注释 —— 比较的是**接口**，不是排版
        body[..end]
            .lines()
            .map(|l| l.split("//").next().unwrap_or("").trim())
            .filter(|l| l.starts_with("@location") || l.starts_with("@builtin"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    let vertex = extract(&build, "VERTEX_SHADER_WGSL");
    let fragment = extract(&build, "FRAGMENT_SHADER_WGSL");

    assert!(
        vertex.lines().count() >= 6,
        "抽取到的字段太少（{} 行）⇒ 抽取逻辑坏了，不是接口对了",
        vertex.lines().count()
    );
    assert_eq!(
        vertex, fragment,
        "顶点与片元两份 `VertexOutput` 不一致 —— 它们是同一接口的两份副本，必须逐字段相同。\n\
         \n  顶点: {vertex}\n  片元: {fragment}\n"
    );
}


/// 🔴 **`RV3D_*` 开关一律走 `crate::syscfg`，不许用 `std::env::var`**。
///
/// 存在理由（2026-10-12）：`syscfg` 的存在就是为了 Android —— **应用进程拿不到自定义
/// 环境变量**，只能读 `setprop` 对应的系统属性。而本仓曾有 **81 处** 用
/// `std::env::var("RV3D_...")` 读开关，那些开关在真机上**全是哑的**：
/// 设了 `debug.sf.ai_diag`、`debug.sf.no_terrain_field`、`debug.sf.debug_shadow` 都毫无反应，
/// 而代码里看不出任何异常 —— 排查时会一路怀疑到别的地方去。
/// （同形：教训 36「工具跑不起来本身就是一条要修的缺陷」。）
///
/// 判据 = 扫**全部生产源码**（`syscfg.rs` 自身除外）：
/// * `env::var("RV3D_...")`（字面量）⇒ 失败；
/// * `env::var(<非字面量>)` ⇒ **也失败** —— 间接传名时判据无法确认它读的不是 `RV3D_*`。
///   这一条是 2026-10-15 补的：旧判据只认字面量，而
///   `cpu.rs::env_workers("RV3D_SCENE_WORKERS", 8)` 把开关名当参数传、函数体里写
///   `std::env::var(key)` ⇒ **判据看不见**，于是那处漏网至今。
///   **判据的模式匹配被间接调用绕过**，是这类判据最典型的失效形态。
/// * `config.rs` 读 `HOME` / `USERPROFILE`（字面量、非 `RV3D_`）仍然合法。
#[test]
fn rv3d_switches_never_read_std_env() {
    let mut hits: Vec<String> = Vec::new();
    let mut scanned = 0usize;
    for entry in walkdir_src(std::path::Path::new("src")) {
        let text = std::fs::read_to_string(&entry).expect("读源码失败");
        scanned += 1;
        // `syscfg.rs` 自己就是那唯一允许按**变量名**读 RV3D_* 的地方
        if entry.file_name().map(|f| f == "syscfg.rs").unwrap_or(false) {
            continue;
        }
        for (lineno, line) in text.lines().enumerate() {
            // 跳过注释行（文档里会引用旧写法做说明）
            let code = line.split("//").next().unwrap_or("");
            let Some(pos) = code.find("env::var(") else {
                continue;
            };
            let arg = &code[pos + "env::var(".len()..];
            if arg.starts_with('\"') {
                // 字面量：只有 RV3D_* 才必须走 syscfg（`config.rs` 读 HOME / USERPROFILE 是合法的）
                if arg.starts_with("\"RV3D_") {
                    hits.push(format!("{}:{}  （字面量）", entry.display(), lineno + 1));
                }
            } else {
                // 🔴 **非字面量 = 间接传名 ⇒ 一律算命中。**
                //
                // 这条是 2026-10-15 补的，因为旧判据**只认字面量** `env::var("RV3D_`，
                // 而 `cpu.rs::env_workers("RV3D_SCENE_WORKERS", 8)` 把开关名当**参数**传进去、
                // 函数体里写的是 `std::env::var(key)` ⇒ **判据看不见**，
                // 于是"81 处已迁移"之后仍有这一处漏网（`RV3D_SCENE_WORKERS` /
                // `RV3D_AI_WORKERS` 在 Android 上用 setprop 调不动）。
                // **判据的模式匹配被间接调用绕过**，是这类判据最典型的失效形态。
                hits.push(format!(
                    "{}:{}  （非字面量参数 ⇒ 判据无法确认它读的不是 RV3D_*）",
                    entry.display(),
                    lineno + 1
                ));
            }
        }
    }
    // fail-closed：扫不到代码说明扫描面坏了，不是"通过"
    assert!(scanned >= 50, "扫描面异常（只扫到 {scanned} 个文件）⇒ 不是通过");
    assert!(
        hits.is_empty(),
        "这些地方用 std::env::var 读 RV3D_* 开关 ⇒ Android 上会静默失效，\
         请改用 crate::syscfg::cfg / flag / is_set / parse：\n  {}",
        hits.join("\n  ")
    );
}

/// 递归收集 `dir` 下的所有 `.rs`（测试辅助；不引第三方依赖）。
fn walkdir_src(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }
    out
}


/// 🔴 **`CameraUniform` 的字节偏移必须与 `build.rs` 里 WGSL `ViewProj` 的声明逐一对齐**。
///
/// 存在理由（2026-10-13）：排查运动向量的"恒定非零"时，我只能**人工数**
/// WGSL 里7 个 `_mesh_reserved_*` 填够没有 —— 而这类错误**两边都不会报错**：
/// 偏移差了，着色器读到的就是隔壁字段（本例里是 `planes`/`cam_pos`），
/// 画面看着正常、只有运动向量默默是错的。全仓此前**没有任何测试**读过这份布局。
///
/// 判据 = 把两边的期望值都写成字面量钉死。**改任一侧的字段顺序/类型都会让它变红**。
#[test]
fn camera_uniform_layout_matches_wgsl_view_proj() {
    use std::mem::{offset_of, size_of};
    // 这些数字同时对应 build.rs 的 WGSL `struct ViewProj`：
    //   view 0 / proj 64 / lod_params 128 / _mesh_reserved_a..g 144..256
    //   / prev_view_proj 256 / debug_params 320
    assert_eq!(offset_of!(CameraUniform, view), 0);
    assert_eq!(offset_of!(CameraUniform, proj), 64);
    assert_eq!(offset_of!(CameraUniform, lod_params), 128);
    assert_eq!(
        offset_of!(CameraUniform, planes),
        144,
        "planes 必须紧接 lod_params —— 它对应 WGSL 的 7 个 _mesh_reserved 里的前 6 个"
    );
    assert_eq!(offset_of!(CameraUniform, cam_pos), 240);
    assert_eq!(
        offset_of!(CameraUniform, prev_view_proj),
        256,
        "🔴 prev_view_proj 必须在 256 —— 它是 WGSL 里 7 个 _mesh_reserved 之后那个字段。\
         偏移错了着色器会读到别的矩阵，**不报任何错**，只是运动向量恒为非零的错值"
    );
    assert_eq!(offset_of!(CameraUniform, debug_params), 320);
    assert_eq!(size_of::<CameraUniform>(), 336);
}

/// **桌面侧的「串行 vs 线程池」剔除微基准。**
///
/// 存在理由（2026-10-13）：手机上实测剔除走线程池是**净损失** —— 交替 A/B 三对全胜
/// （中位 1213 → 778µs），于是把**默认**改成了串行（`RV3D_CULL_PARALLEL=1` 可回退）。
///
/// 🔴 **但桌面侧从未验证过。** 手机上线程叫醒/自旋 join 的开销 ≈ 单段工作量本身；
/// 桌面（16C/32T，叫醒延迟低一个数量级）完全可能**反过来**。
/// ⇒ 那就成了「用手机的数据改了桌面的默认值」，是回归。
///
/// 跑法（⚠️ 必须 `--nocapture` 才看得到表）：
/// ```text
/// cargo test --release cull_parallel_vs_serial_microbench -- --nocapture --test-threads=1
/// ```
///
/// ⚠️ 只测**阶段 A（视锥 + 近/远分档）** —— 那正是两条路的差异所在；
/// 阶段 B（搬运）两条路共用同一份实现，与调度策略无关。
#[cfg(test)]
mod cull_sched_microbench {
    use super::*;

    /// 实例数取**生产当前值**（内圈 ±64m @2m + 外圈 4m）。
    const N: usize = 18011;
    /// 交替轮数。按仓库教训 45：单对说明不了任何事，n ≥ 5 才报中位数。
    const ROUNDS: usize = 7;

    struct Rng(u64);
    impl Rng {
        fn next_f32(&mut self) -> f32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            ((self.0 >> 11) as f32) / ((1u64 << 53) as f32)
        }
    }

    /// 视锥平面：**用生产同一份提取函数**，从一个真实机位算出来。
    ///
    /// 🔴 第一版这里用的是"随机归一化平面"，结果**可见数恒为 0** ——
    /// 剔除全灭 ⇒ 分类那一段空转，基准只测了视锥测试的一半，
    /// 却照样打印出"串行快 33%"这种看着像结论的数字。
    /// **这就是仓库教训 46 的形态：工具跑成了，但它什么也没测。**
    /// ⇒ 现在用真实视锥，并在下面**断言可见数不能为 0**。
    fn real_frustum_planes() -> [[f32; 4]; 6] {
        let proj = glam::Mat4::perspective_rh(70f32.to_radians(), 16.0 / 9.0, 1.0, 600.0);
        let view = glam::Mat4::look_at_rh(
            glam::Vec3::new(0.0, 10.0, 0.0),
            glam::Vec3::new(0.0, 0.0, -100.0),
            glam::Vec3::Y,
        );
        Renderer::extract_frustum_planes(view, proj)
    }

    fn classify_near(
        planes: &[[f32; 4]; 6],
        cx: &[f32],
        cy: &[f32],
        cz: &[f32],
        idx: &[u32],
        near_sq: f32,
    ) -> u32 {
        let _ = planes;
        let mut near = 0u32;
        for &gi in idx {
            let i = gi as usize;
            let (dx, dy, dz) = (cx[i], cy[i], cz[i]);
            if dx * dx + dy * dy + dz * dz < near_sq {
                near += 1;
            }
        }
        near
    }

    /// 串行：单段直接跑（= `cull_and_upload` 里 `cull_serial == true` 那条路）。
    fn phase_a_serial(
        planes: &[[f32; 4]; 6],
        cx: &[f32],
        cy: &[f32],
        cz: &[f32],
        radii: &[f32],
        scratch: &mut [u32],
        near_sq: f32,
    ) -> u32 {
        let mut local: Vec<u32> = Vec::with_capacity(scratch.len());
        Renderer::cull_spheres_dispatch(cx, cy, cz, radii, planes, &mut local);
        for (k, &li) in local.iter().enumerate() {
            scratch[k] = li;
        }
        classify_near(planes, cx, cy, cz, &scratch[..local.len()], near_sq)
    }

    /// 并行：走池子，段数 = `cull_segment_count(workers)`。
        fn phase_a_parallel(
        pool: &crate::engine::cpu::ThreadPool,
        nw: usize,
        planes: &[[f32; 4]; 6],
        cx: &[f32],
        cy: &[f32],
        cz: &[f32],
        radii: &[f32],
        scratch: &mut [u32],
        near_sq: f32,
    ) -> u32 {
        use std::sync::atomic::{AtomicU32, Ordering};
        let seg_near: Vec<AtomicU32> = (0..nw).map(|_| AtomicU32::new(0)).collect();
        let seg_ref = &seg_near;
        pool.par_for_each_mut(scratch, move |seg, start, seg_slice| {
            let end = start + seg_slice.len();
            let mut local: Vec<u32> = Vec::with_capacity(seg_slice.len());
            Renderer::cull_spheres_dispatch(
                &cx[start..end],
                &cy[start..end],
                &cz[start..end],
                &radii[start..end],
                planes,
                &mut local,
            );
            for (k, &li) in local.iter().enumerate() {
                seg_slice[k] = (start + li as usize) as u32;
            }
            seg_ref[seg].store(
                classify_near(planes, cx, cy, cz, &seg_slice[..local.len()], near_sq),
                Ordering::Relaxed,
            );
        });
        seg_near.iter().map(|a| a.load(Ordering::Relaxed)).sum()
    }

    #[test]
    fn cull_parallel_vs_serial_microbench() {
        let mut rng = Rng(0xC011_2026);
        let planes = real_frustum_planes();
        let mut cx = Vec::with_capacity(N);
        let mut cy = Vec::with_capacity(N);
        let mut cz = Vec::with_capacity(N);
        let mut radii = Vec::with_capacity(N);
        for _ in 0..N {
            cx.push(rng.next_f32() * 512.0 - 256.0);
            cy.push(0.0);
            cz.push(rng.next_f32() * 512.0 - 256.0);
            radii.push(2.0f32.sqrt() * 2.0);
        }
        let near_sq = f32::MAX; // 与生产一致：障碍 marker 恒走近档

        // 🔴 先验一次：可见数必须落在"确实有工作量"的区间，否则整批数字作废。
        //    （见 `real_frustum_planes` 的注释：第一版随机平面时这里是 0。）
        let mut probe = vec![0u32; N];
        let visible_probe =
            phase_a_serial(&planes, &cx, &cy, &cz, &radii, &mut probe, near_sq);
        assert!(
            visible_probe > N as u32 / 20,
            "可见数 {visible_probe}/{N} 太少（<5%）⇒ 分类段几乎是空转，基准没有区分度。\
             先确认视锥/实例分布是合理的，别拿这份数字当结论"
        );
        println!(
            "[cull-sched] 可见 {visible_probe}/{N}（{:.1}%）—— 分类段确实在工作",
            visible_probe as f64 / N as f64 * 100.0
        );

        let pool = crate::engine::cpu::scene_pool();
        let nw = cull_segment_count(pool.workers());
        println!(
            "\n[cull-sched] 实例 {N}，池 workers={}，并行段数={nw}，轮数={ROUNDS}",
            pool.workers()
        );

        let mut serial_us: Vec<u128> = Vec::new();
        let mut parallel_us: Vec<u128> = Vec::new();
        let mut scratch = vec![0u32; N];
        let mut agree = 0usize;

        for r in 0..ROUNDS {
            // 🔴 同轮轮转（教训 45 ②）：奇数轮先串行、偶数轮先并行 ——
            //    不许一个臂连跑几轮（外部干扰周期是分钟级）。
            let serial_first = r % 2 == 0;
            // ⚠️ 写成 `if/else` 两端各自求值（而不是先给 `let mut` 初值再在两个分支里赋值）——
            //    后者编译器会报 `value assigned is never read`，而 `cargo build --release`
            //    **根本不编译 cfg(test) 代码**，那道 0 警告关口看不见这些。
            let do_serial = |scratch: &mut [u32]| {
                let t = std::time::Instant::now();
                let n = phase_a_serial(&planes, &cx, &cy, &cz, &radii, scratch, near_sq);
                (t.elapsed().as_micros(), n)
            };
            let do_parallel = |scratch: &mut [u32]| {
                let t = std::time::Instant::now();
                let n = phase_a_parallel(
                    pool, nw, &planes, &cx, &cy, &cz, &radii, scratch, near_sq,
                );
                (t.elapsed().as_micros(), n)
            };
            let (s_res, p_res) = if serial_first {
                let a = do_serial(&mut scratch);
                let b = do_parallel(&mut scratch);
                (a, b)
            } else {
                let b = do_parallel(&mut scratch);
                let a = do_serial(&mut scratch);
                (a, b)
            };
            // 🔴 两臂**可见数必须相同**，否则测的不是同一件事
            assert_eq!(
                s_res.1, p_res.1,
                "串行与并行算出的可见数必须相同（第 {} 轮）",
                r + 1
            );
            agree += 1;
            serial_us.push(s_res.0);
            parallel_us.push(p_res.0);
            println!(
                "  第 {} 轮  串行 {:>6}µs   并行 {:>6}µs   可见 {}",
                r + 1,
                s_res.0,
                p_res.0,
                s_res.1
            );
        }

        let sm = {
            let mut v = serial_us.clone();
            v.sort_unstable();
            v[v.len() / 2]
        };
        let pm = {
            let mut v = parallel_us.clone();
            v.sort_unstable();
            v[v.len() / 2]
        };
        let serial_wins = serial_us
            .iter()
            .zip(parallel_us.iter())
            .filter(|(s, p)| s < p)
            .count();
        let diff_pct = (pm as f64 - sm as f64).abs() / pm.max(1) as f64 * 100.0;
        println!(
            "\n[cull-sched] 中位：串行 {sm}µs / 并行 {pm}µs  ⇒ 串行{}{:.1}%",
            if sm < pm { "快 " } else { "慢 " },
            diff_pct
        );
        println!("[cull-sched] 串行胜 {serial_wins}/{ROUNDS} 轮；可见数一致 {agree}/{ROUNDS}");
        // 🔴 **三态判定，不是二态。** 中位数打平/翻转时说"无差别"，**别说"划算"** ——
        //    那是把一个没测出差异的结果包装成支持结论的证据（教训 46 的形态）。
        //
        // 实测证据（2026-10-14，本机 8 worker，同一二进制连跑 **8** 次）：
        //   run1 串行 22 / 并行 26 → 串行快 15.4%      run5 串行 34 / 并行 26 → 串行慢 30.8%
        //   run2 串行 31 / 并行 34 → 串行快  8.8%      run6 串行 36 / 并行 20 → 串行慢 80.0%
        //   run3 串行 37 / 并行 30 → 串行慢 23.3%      run7 串行 24 / 并行 23 → 串行慢  4.3%
        //   run4 串行 19 / 并行 15 → 串行慢 26.7%      run8 串行 20 / 并行 23 → 串行快 13.0%
        //   中位：串行 27.5µs / 并行 24.5µs ⇒ **并行快约 11%，8 次里赢 5 次**
        //
        // ⇒ 桌面侧**略偏并行**，但量级只有 ~3µs —— 相对桌面满速整帧（~2500µs）是 **0.12%**，
        //   远在可感知/可优化阈值之下。**本基准决定不了桌面默认值**，它只证明
        //   「桌面不会因为走串行而明显变差」。
        // ⇒ **默认仍取串行**：手机侧是明确的 -36%（1213→778µs，交替 A/B 三对全胜），
        //   桌面侧是 0.12% 的噪声级差异 ⇒ 一个默认值覆盖两边是合理的。
        //   若将来桌面变成 CPU 受限（现在不是），再按平台分流。
        let noise_floor_pct = 25.0; // 8 次的跨度是 15.4% ~ -80%，方向会翻转；阈值取 25
        if diff_pct < noise_floor_pct {
            println!(
                "[cull-sched] ⇒ 本机**无差别**（差 {diff_pct:.1}% < {noise_floor_pct:.0}% 噪声阈，\
                 同二进制三次跑方向会翻转）⇒ **本基准决定不了桌面默认值**。\
                 唯一确定的是：手机侧串行明确更快（交替 A/B 三对全胜，1213→778µs）⇒ 保持串行"
            );
        } else if sm < pm {
            println!("[cull-sched] ⇒ 本机**串行更快**（{diff_pct:.1}%）⇒ 与手机结论同向");
        } else {
            println!(
                "[cull-sched] ⇒ 本机**并行更快**（{diff_pct:.1}%）⇒ 与手机结论相反；\
                 若复跑仍稳定，考虑按平台分流默认值"
            );
        }
    }
}

/// 🔴 **`acquire` 成功之后的任何早退，都必须判定 `gpu_stalled`。**
///
/// 存在理由（2026-10-15，外部复核指出 A3，已对着代码确认）：
/// 走到那个位置时有两件有后果的事已经发生 ——
///   ① `acquire_next_image` 成功 ⇒ `image_available_semaphores[current_frame]` 已被 signal，
///      而该信号量**不随交换链重建而重建**；
///   ② `reset_fences` 成功 ⇒ 本槽位围栏已是 **Unsignaled**。
/// 此时裸 `?` 返回 ⇒ `queue_submit` 永不执行 ⇒ **围栏永不 signal**；又因为末尾的
/// `current_frame` 自增也被跳过 ⇒ 下一帧仍用同一槽位，在 `wait_for_fences(5s)` 上死等，
/// 连续 3 次超时（**15 秒**）才落 `gpu_stalled` —— 这段时间整个进程像卡死。
///
/// 🔴 **这条判据为什么是"断言纯函数"而不是"扫源码"**：
/// 第一版写的是"扫 `render()` 里 `reset_fences`→`queue_submit` 这段，看每个 `return Err`
/// 之前 40 行内有没有 `self.gpu_stalled = true`"。**反向验证时我把那行塞进了
/// `if false { ... }` 死代码块，判据照样通过** —— 文本扫描在这里就是**说谎的关口**
/// （`pitfalls/lying-gates.md` 的形态；我在同一批里已经因为"判据匹配到自己的文档"栽过一次）。
/// ⇒ 把决策抽成纯函数 `abort_after_acquire`，判据直接断言它的返回值。
#[test]
fn aborting_after_a_successful_acquire_always_stalls_the_renderer() {
    let (stalled, msg) = abort_after_acquire("测试原因");
    assert!(
        stalled,
        "acquire 成功之后早退**必须**置 gpu_stalled —— 否则围栏永不 signal，\
         下一帧在 wait_for_fences 上死等 15 秒"
    );
    assert!(
        msg.contains("测试原因"),
        "日志必须带上原始原因（否则现场只剩一句「卡了 15 秒」，查不下去）"
    );
    assert!(
        msg.contains("死等"),
        "日志要把**后果**讲明白：这条路的代价是 15 秒死等，不是普通错误"
    );
}

/// 配套：`frame.rs` 的**三处**早退点必须都走 `abort_after_acquire`，
/// 不许有人绕过它写回裸 `?`。
///
/// ⚠️ 这条是源码级判据，所以只做**最不容易失效**的断言 —— 数调用次数，
/// 而不是匹配周围文本（后者会被注释、死代码、换行格式绕过去）。
/// 真正的语义由上面那条纯函数判据保证，这条只负责"接线没被拆掉"。
///
/// 2026-12-15 复核 UR-06：第三处 = `queue_submit` 失败（原来裸 `?`，漏接）。
#[test]
fn frame_rs_abort_sites_go_through_the_helper() {
    let src = include_str!("frame.rs");
    let prod = src.split("#[cfg(test)]").next().unwrap_or(src);
    let n = prod.matches("abort_after_acquire(").count();
    assert!(
        n >= 3,
        "frame.rs 里只找到 {n} 处 abort_after_acquire 调用（应 ≥3：录制失败 / \
         render-finished 信号量缺失 / queue_submit 失败）—— 有人把某处改回了裸 `?`？"
    );
}

/// 🔴 **PT 的两个调试入口必须走 `pt_destroy_assets`，且不许用场景的盒数当本次的盒数。**
///
/// 存在理由（2026-10-15，外部复核指出 A5，已对着代码确认，三处都属实）：
///
/// **① 漏释放**：`run_pt_view` / `run_pt_bench` 的清理块只写了两句
/// `ext.destroy_acceleration_structure(tlas/blas)` —— 那销毁的只是**两个 AS 对象**，
/// 而 `PtAssets` 还持着 **7 组 buffer + device memory**（verts / idx / inst / mat /
/// scratch / tlas_buf / blas_buf）⇒ **每次调用都永久泄漏一批显存**。
/// `pt_destroy_assets` 本来就是为这件事写的（`pt_assets.rs`），
/// `pt_set_scene_markers` 一直在正确使用它 —— 只有这两个调试入口漏了。
///
/// **② `run_pt_view` 还漏了回读缓冲**：`read_buf`/`read_mem`（`size*size*4` 字节）
/// 从头到尾没有一句销毁。
///
/// **③ 盒数传错**：`run_pt_view` 收的是 `boxes: &[PtBox]`（任意长度），加速结构也按
/// `boxes.len()` 建、按 `boxes.len()` 录，**唯独交给 `pack` 的盒体/道具分流边界写成了
/// `self.pt_box_count`（场景当前的盒数）** ⇒ 两者不等时片元着色器里的分流就错位，
/// 画错东西且不报错。`record.rs` 那条**是**场景自己建的盒，用 `pt_box_count` 才对 ——
/// 所以判据只针对 `pt_render.rs`，别一概而论。
///
/// ⚠️ 剔除注释行：解释这个坑的注释里**故意**引用了旧的 `self.pt_box_count`。
#[test]
fn pt_debug_entries_release_assets_and_use_the_passed_box_count() {
    let src = include_str!("pt_render.rs");
    let prod = src.split("#[cfg(test)]").next().unwrap_or(src);
    let code: String = prod
        .lines()
        .filter(|l| {
            let t = l.trim_start();
            !(t.starts_with("//") || t.starts_with("*") || t.starts_with("/*"))
        })
        .collect::<Vec<_>>()
        .join("\n");

    // ① 三处入口都得释放资产：场景重建分支直接走 `pt_destroy_assets`；两个调试入口
    //    第 37 批（UR-12）起改由 `PtAssetsGuard` 兜底（Drop → `pt_destroy_assets_raw`）。
    let n = code.matches("pt_destroy_assets(").count();
    assert!(
        n >= 1,
        "pt_render.rs 里找不到 `pt_destroy_assets` 调用（道具几何重建分支）—— \
         有人又只手写两句销毁 AS 了，那会漏掉 PtAssets 里 7 组 buffer+memory"
    );
    let guarded = code.matches("PtAssetsGuard::from_assets(").count();
    assert!(
        guarded >= 2,
        "pt_render.rs 里只有 {guarded} 处 `PtAssetsGuard::from_assets`（应 ≥2：run_pt_view + \
         run_pt_bench）—— 调试入口的资产又没人兜错误路径了"
    );

    // ② 不许**读**场景的盒数当成本次的盒数（`record.rs` 那条不在此文件，不受影响）
    //
    // ⚠️ 判据只禁**读取**，不禁**写入**：本文件里有 `self.pt_box_count = n;` 两处
    // （道具几何变化时更新场景自身的盒数），那是**合法的**。
    // 第一版判据写成 `!code.contains("self.pt_box_count")`，把这两处写入也算了进去
    // ⇒ 判据恒红。（"判据的模式匹配抓到了不该抓的东西" —— 与判43/判44/判45 同一类。）
    let reads: Vec<String> = code
        .lines()
        .filter(|l| l.contains("self.pt_box_count") && !l.contains("self.pt_box_count ="))
        .map(|l| l.trim().to_string())
        .collect();
    assert!(
        reads.is_empty(),
        "pt_render.rs 里**读**了 `self.pt_box_count`：{reads:?}\n\
         `run_pt_view`/`run_pt_bench` 收的是任意长度的 `boxes`，分流边界必须来自\
         `boxes.len()`；用场景的盒数会让片元着色器的盒体/道具分界错位（画错东西且不报错）"
    );
}

/// 🔴 **初始化 / 重建命令缓冲时不许"占位录制"。**
///
/// 存在理由（2026-10-15，外部复核指出 A2，已对着代码确认）：
/// `init_command_buffers` 与 `recreate_command_buffers` 原来都对每个在飞槽位录一遍
/// `record_command_buffer(..)`，而那些命令缓冲**永远不会被提交**（`render()` 每帧重录
/// 当前槽位）。它在"帧内容"上是空操作，**但有副作用** —— PT 通路开着时
/// `record_command_buffer` 会通过 `Cell` 改渲染器状态：
///   · 刚置上的 `pt_reset = true`（取景变化 ⇒ 要求清空累积）被下一次占位录制**清成 false**；
///   · `pt_frame` 被**推进到"在飞槽位数"**。
/// ⇒ 真正第一帧提交时着色器收到的是 `reset = false, frame = 2`，**首帧清零被整个跳过**
/// ⇒ 累积图里混进上一轮残影或未初始化数据（PT 默认关，只在开 PT 时表现，
/// 且表现为"看着像拖影"的静默错误）。
///
/// ⚠️ 判据只扫这两个函数体（`render()` 里那次**必须**保留 —— 它是唯一的真正录制路径）。
#[test]
fn command_buffer_init_and_recreate_never_pre_record() {
    let src = include_str!("swapchain.rs");
    let prod = src.split("#[cfg(test)]").next().unwrap_or(src);

    for fname in [
        "pub(crate) fn init_command_buffers(",
        "pub(crate) fn recreate_command_buffers(",
    ] {
        let start = prod
            .find(fname)
            .unwrap_or_else(|| panic!("swapchain.rs 里找不到 {fname}"));
        let rest = &prod[start..];
        // 函数体的近似边界：下一个同缩进的 `pub(crate) fn `
        let end = rest[1..]
            .find("\n    pub(crate) fn ")
            .map(|i| i + 1)
            .unwrap_or(rest.len());
        let body = &rest[..end];
        let code: String = body
            .lines()
            .filter(|l| {
                let t = l.trim_start();
                !(t.starts_with("//") || t.starts_with("*") || t.starts_with("/*"))
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            !code.contains("record_command_buffer"),
            "{fname} 里又在做占位录制了 —— 那些命令缓冲永不提交，却会推进 PT 的\
             `pt_reset`/`pt_frame`，导致重建后第一帧不清空累积图。\
             删掉它：新命令缓冲只有录过才能提交，而唯一的提交路径在 render() 里、\
             提交前必然先录一次。"
        );
    }

    // 前置自检（教训 27）：确认扫描面真的切到了函数体，而不是切了个空串
    let probe_start = prod.find("pub(crate) fn init_command_buffers(").unwrap();
    assert!(
        prod[probe_start..].len() > 200,
        "函数体切得太短 ⇒ 这条判据可能什么也没扫到"
    );
}

/// 🔴 **`Drop for Renderer` 必须把这三组资源也释放掉。**
///
/// 存在理由（2026-10-15，外部复核指出 A4，已对着代码确认）：
/// `drop.rs` 是**手抄的一份 `destroy_swapchain` 副本**，抄漏了三样 ——
///   · `msaa_*` 三件套（`destroy_swapchain` 里有，drop 里没有）；
///   · `scene_*` 三件套（`2026-10-11` 新增的离屏场景图，**两处都没有** ——
///     重建路径靠 `init_scene_resources` 自己"先拆旧的"兜住，退出时没人管）；
///   · `hud_render_pass`（只销毁了 `render_pass` / `shadow_render_pass`，
///     而 HUD overlay 用的是**独立**的 render pass）。
///
/// ⚠️ 影响面**比"每次重建都泄漏"小得多**（Vulkan 对象在进程退出时由驱动回收），
/// 所以这条排在最后修。但**手抄一份销毁清单 ⇒ 两边静默分叉**这件事本身值得钉住
/// （仓库教训 15 的同一形态：多份副本、单一定义缺失）。
///
/// 判据是源码级的 —— `drop.rs` 是退出路径，单测构造不出"真的 drop 一次"的场景；
/// 这里断言的是**这些字段确实出现在销毁调用里**（注释行照例剔除）。
#[test]
fn renderer_drop_releases_msaa_scene_and_hud_render_pass() {
    let src = include_str!("drop.rs");
    let prod = src.split("#[cfg(test)]").next().unwrap_or(src);
    let code: String = prod
        .lines()
        .filter(|l| {
            let t = l.trim_start();
            !(t.starts_with("//") || t.starts_with("*") || t.starts_with("/*"))
        })
        .collect::<Vec<_>>()
        .join("\n");

    for field in [
        "msaa_images",
        "msaa_image_memory",
        "msaa_image_views",
        "scene_images",
        "scene_image_memory",
        "scene_image_views",
        "hud_render_pass",
    ] {
        assert!(
            code.contains(field),
            "renderer/drop.rs 里没有释放 `{field}` —— 手抄的销毁清单又和 \
             `destroy_swapchain` / `init_scene_resources` 分叉了。\
             （进程退出时漏一次，影响小；但「两份清单静默不一致」才是要防的东西。）"
        );
    }

    // 前置自检（教训 27）：确认扫描面不是空串
    assert!(
        code.contains("destroy_fence") && code.len() > 2000,
        "drop.rs 的扫描面看起来不对（长度 {}）⇒ 这条判据可能什么也没扫到",
        code.len()
    );
}

/// 🔴 **`init_texture` 创建的每个纹理句柄都必须在 `Drop for Renderer` 里释放。**
///
/// 存在理由（2026-12-15 复核轮）：2026-10-24 新增的建筑立面贴图（binding 13）
/// 在 `textures.rs` 里创建并赋值给 `wall_image` / `wall_memory` / `wall_image_view`，
/// 但 `drop.rs` 的手抄释放表只列了 skin_marker / skin_npc / ground_detail / prop_atlas 四组 ——
/// 退出时这三个对象没人销毁（进程退出时驱动兜底回收，所以不崩不报错，
/// 但验证层会报对象泄漏）。`tools/audit_vk_resources.py` 抓到了它。
///
/// 判据是源码级的：从 `textures.rs` 的生产代码里抽出所有 `self.<字段> =` 赋值，
/// 只取句柄型字段（`_image` / `_image_view` / `_view` / `_memory` / `_sampler`），
/// 断言每个字段名都出现在 `drop.rs` 的非注释代码里。
/// 反向验证：把 `drop.rs` 里的 `wall_image` 三项删掉 ⇒ 本判据立即红。
#[test]
fn renderer_drop_releases_every_texture_handle_created_by_init_texture() {
    let src = include_str!("textures.rs");
    let prod = src.split("#[cfg(test)]").next().unwrap_or(src);
    let mut fields: Vec<String> = Vec::new();
    for line in prod.lines() {
        let t = line.trim_start();
        if t.starts_with("//") {
            continue;
        }
        let Some(rest) = t.strip_prefix("self.") else {
            continue;
        };
        let Some((name, rhs)) = rest.split_once('=') else {
            continue;
        };
        if rhs.starts_with('=') {
            continue;
        }
        let name = name.trim();
        if !(name.ends_with("_image")
            || name.ends_with("_image_view")
            || name.ends_with("_view")
            || name.ends_with("_memory")
            || name.ends_with("_sampler"))
        {
            continue;
        }
        fields.push(name.to_string());
    }
    fields.sort();
    fields.dedup();
    // 前置自检：确实抽到了初始化函数里的赋值（不是空集）
    assert!(
        fields.len() >= 15 && fields.iter().any(|f| f == "wall_image"),
        "textures.rs 里抽到的纹理句柄赋值太少（{}）⇒ 扫描面可能不对：{fields:?}",
        fields.len()
    );

    let drop_src = include_str!("drop.rs");
    let drop_prod = drop_src.split("#[cfg(test)]").next().unwrap_or(drop_src);
    let drop_code: String = drop_prod
        .lines()
        .filter(|l| {
            let t = l.trim_start();
            !(t.starts_with("//") || t.starts_with("*") || t.starts_with("/*"))
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        drop_code.contains("destroy_image") && drop_code.len() > 2000,
        "drop.rs 的扫描面看起来不对（长度 {}）⇒ 这条判据可能什么也没扫到",
        drop_code.len()
    );

    let missing: Vec<&String> = fields
        .iter()
        .filter(|f| !mentions_renderer_field(&drop_code, f))
        .collect();
    assert!(
        missing.is_empty(),
        "这些纹理句柄在 textures.rs 里创建/赋值了，但 drop.rs 的释放清单里找不到：{missing:?}"
    );
}

/// 按完整标识符边界判断 `code` 里是否用到某字段（`self.<f>` / `.` 换行后的 `.field` / 裸名均可）。
///
/// 不能直接 `contains(field)`：`wall_image` 是 `wall_image_memory` 的前缀、
/// `ssao_pipeline` 是 `ssao_pipeline_layout` 的前缀 —— 删掉真正那一行之后子串仍会被另一行命中
/// ⇒ 判据恒真（教训 14 同形）。也**不能**只找 `self.<field>`：多行链式调用会写成
/// `self\n .depth_resolve_images`，`self.` 与字段名不在同一行。
fn mentions_renderer_field(code: &str, field: &str) -> bool {
    let bytes = code.as_bytes();
    let f = field.as_bytes();
    let mut from = 0;
    while let Some(rel) = code[from..].find(field) {
        let pos = from + rel;
        let before_ok = pos == 0 || !(bytes[pos - 1].is_ascii_alphanumeric() || bytes[pos - 1] == b'_');
        let end = pos + f.len();
        let after_ok = end >= bytes.len() || !(bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_');
        if before_ok && after_ok {
            return true;
        }
        from = pos + 1;
    }
    false
}

/// 🔴 **`dstStage` 是「加速结构构建」的屏障，`dstAccessMask` 不许带 `SHADER_READ`。**
///
/// 存在理由（2026-10-15，外部复核指出 A6，已对着 Vulkan 规范确认）：
/// `pt_render.rs` 里 BLAS 写完 → TLAS 读的那个屏障，`dstStageMask` 是
/// `ACCELERATION_STRUCTURE_BUILD_KHR`，而规范要求该阶段下 `dstAccessMask`
/// **只能**含 `ACCELERATION_STRUCTURE_READ/WRITE` ⇒ 带上 `SHADER_READ` 就是
/// `VUID-vkCmdPipelineBarrier-dstAccessMask-02816`（**开验证层会直接报出来**）。
///
/// ⚠️ 删掉它是安全的："着色器读 TLAS"那条依赖由**另一个**屏障表达
/// （`dstStage = COMPUTE_SHADER` + `dstAccessMask = ACCELERATION_STRUCTURE_READ_KHR`）。
///
/// ⚠️ 本判据刻意写得**窄**：只钉这一个**具体**的非法组合，不做"凡是屏障都检查"的通用扫描。
/// 通用扫描要么误报（本仓有几十处合法屏障），要么需要真正解析 Vulkan 语义 ——
/// 那超出源码级判据能可靠做的范围。**窄判据的代价是覆盖面小，收益是不会说谎。**
#[test]
fn accel_build_barrier_never_requests_shader_read() {
    let src = include_str!("pt_render.rs");
    let prod = src.split("#[cfg(test)]").next().unwrap_or(src);
    let code: String = prod
        .lines()
        .filter(|l| {
            let t = l.trim_start();
            !(t.starts_with("//") || t.starts_with("*") || t.starts_with("/*"))
        })
        .collect::<Vec<_>>()
        .join("\n");

    assert!(
        !code.contains("ACCELERATION_STRUCTURE_READ_KHR | vk::AccessFlags::SHADER_READ"),
        "pt_render.rs 里又出现 `ACCELERATION_STRUCTURE_READ_KHR | SHADER_READ` —— \
         那个组合只会在 `dstStage = ACCELERATION_STRUCTURE_BUILD_KHR` 的屏障里出现，\
         而该阶段不支持 SHADER_READ ⇒ VUID-vkCmdPipelineBarrier-dstAccessMask-02816。\
         着色器读 TLAS 的依赖请写在 dstStage = COMPUTE_SHADER 的那个屏障上。"
    );

    // 前置自检（教训 27）：确认扫描面真的切到了源码，且那个**合法**的屏障还在
    assert!(
        code.contains("ACCELERATION_STRUCTURE_BUILD_KHR"),
        "扫描面里连 ACCELERATION_STRUCTURE_BUILD_KHR 都没有 ⇒ 判据可能什么也没扫到"
    );
    assert!(
        code.contains(".dst_access_mask(vk::AccessFlags::ACCELERATION_STRUCTURE_READ_KHR)"),
        "连那个合法的 compute 屏障都扫不到 —— 扫描面有问题"
    );
}

/// 🔴 **"静态障碍内容没变"的判据必须比「静态前缀」，不能比整表长度。**
///
/// 存在理由（2026-10-15，外部复核指出，已对着代码确认）：
/// `set_world_markers` 原来的判据是 `n == self.markers.len()`，而**同一帧紧随其后的
/// `append_markers`**（`lib.rs` 里两句相邻）会把**弹孔**追加到 `self.markers` 表尾 ⇒
/// 只要场上有 ≥1 个弹孔，下一帧 `self.markers.len()` = `静态数 + 弹孔数`，
/// 与 `n`（纯静态件数）**恒不相等** ⇒
///   · 每帧清空重建 1789 件静态障碍；
///   · `markers_version` 每帧自增 **2** 次；
///   · `upload_markers` 的 `slot_version == markers_version` 也恒不通过
///     ⇒ **退回每帧全量拷贝上传**（正是当初要省掉的那 190~570µs）。
///
/// 弹孔寿命 30 秒 ⇒ **开一枪打在墙上，之后 30 秒每帧都全量上传**。
/// ⇒ 2026-10-13 报的 `mk_up_us 190~570 → 0` **只在纯跑图不开火时成立**。
///
/// ⚠️ 判据**必须包含"旧写法会误判"这一档**：只断言"静态没变时返回 true"抓不到这个 bug ——
/// 关键在于**表里还有动态项时**它还对不对。
#[test]
fn world_marker_skip_compares_the_static_prefix_not_the_whole_table() {
    let mk = |x: f32| WorldMarker {
        model: glam::Mat4::from_translation(glam::Vec3::new(x, 0.0, 0.0)),
        tint: [0.5, 0.5, 0.5, 1.0],
    };
    let to_inst = |m: &WorldMarker| InstanceData {
        model: m.model.to_cols_array(),
        tint: m.tint,
    };

    let statics = [mk(1.0), mk(2.0), mk(3.0)];
    // 表里 = 3 个静态 + 2 个弹孔（弹孔是上一帧 append 进去的）
    let mut stored: Vec<InstanceData> = statics.iter().map(to_inst).collect();
    stored.extend([mk(90.0), mk(91.0)].iter().map(to_inst));

    // ① 正确行为：比静态前缀 ⇒ 内容没变 ⇒ **应该跳过**
    assert!(
        Renderer::world_markers_unchanged(&statics, &stored, 3),
        "静态前缀没变时应当判为「不用重建」—— 否则每帧白重建 1789 件"
    );

    // ② 🔴 **这一条是区分度来源**：旧写法拿 `n` 去比 `stored.len()`（= 5）⇒ 恒不相等。
    //    把旧判据在这里复现一遍，钉住"它确实会误判"，免得将来有人改回去还觉得没差。
    let old_verdict = statics.len() == stored.len();
    assert!(
        !old_verdict,
        "旧写法（n == stored.len()）在「表里还有弹孔」时应当判为 false —— \
         这一档正是 bug 本体；如果它变成 true，说明这条判据的前提已经变了"
    );

    // ③ 静态内容**真的**变了 ⇒ 必须重建
    let changed = [mk(1.0), mk(2.0), mk(4.0)];
    assert!(
        !Renderer::world_markers_unchanged(&changed, &stored, 3),
        "第 3 件静态障碍的坐标变了却没判成「要重建」⇒ 玩家会看到旧位置的门/墙"
    );
    // tint 变同理（它是 marker 皮肤路径的分支依据）
    let mut tinted = [mk(1.0), mk(2.0), mk(3.0)];
    tinted[0].tint = [0.9, 0.1, 0.1, 1.0];
    assert!(
        !Renderer::world_markers_unchanged(&tinted, &stored, 3),
        "tint 变了没判成「要重建」"
    );

    // ④ 件数变了 ⇒ 必须重建（少一件/多一件都要重建，否则会画出多余的旧障碍）
    let fewer = &statics[..2];
    assert!(!Renderer::world_markers_unchanged(fewer, &stored, 3), "静态件数变少应重建");

    // ⑤ 边界：空静态 + 空表 ⇒ 视为没变（别让空关卡每帧重建）
    assert!(
        Renderer::world_markers_unchanged(&[], &[], 0),
        "空表应判为「没变」"
    );
}

/// 🔴 **实例场的"绘制数"必须是实际长度，不是 `INSTANCE_COUNT`（槽位基准）。**
///
/// 存在理由（2026-10-15，外部复核指出，已对着代码确认）：
/// `INSTANCE_COUNT`（= `GRID_SIZE²` = **65536**）是 **slot 布局的基准** ——
/// `MARKER_SLOT_BASE` / `NPC_SLOT_BASE` / 实例缓冲元素数全从它往后排。
/// 但 **2026-10-13 把地面场改成"内外双密度"之后，实例场实际只有 18011 个**
/// （外圈 15360 个 4m 格 + 内圈 1024 格 × 4 个 2m 细分）：
/// ```text
/// field_n=128, step=4m ⇒ 128×128 = 16384 格
/// |格心| < 64 的：每轴 32 个 ⇒ 32×32 = 1024 格 ⇒ ×4 细分 = 4096
/// 外圈 16384 − 1024 = 15360
/// 合计 15360 + 4096 = 18011
/// ```
/// 当时那条改动只说了"`INSTANCE_COUNT` 不动、只是少填一些 ⇒ 槽位布局逐位不变，属于安全改动"
/// —— **槽位布局确实没变，但"要画多少个"是另一回事**：
/// `frame.rs` 的 mesh 分支返回 `(INSTANCE_COUNT, 0)`、`record.rs` 又硬编码
/// `draw_mesh_range(.., INSTANCE_COUNT)` ⇒ 主 pass 与阴影 pass 每帧都按 **65536** 下发
/// ⇒ **多跑 46080 个工作组**，那些槽位是未初始化显存（`create_instance_buffer`
/// 只拷 `instances.len()` 那么多字节）。
///
/// ⚠️ **注意区分两种用法，别一概而论**（本判据只钉"当数量用"的那一种）：
/// * `cmd_draw_indexed(.., 1, 0, 0, INSTANCE_COUNT)` —— 最后那个是 `first_instance`，
///   是"地形 identity 矩阵所在的槽位"（铁律 B 有专门约定）⇒ **合法**；
/// * `draw_mesh_range(.., INSTANCE_COUNT)` / `draw_shadow_range(.., INSTANCE_COUNT, 0)` ——
///   那个位置是**数量** ⇒ 必须是 `instances.len()`。
///
/// ⇒ 源码级判据：`record.rs` / `frame.rs` 里不许把 `INSTANCE_COUNT` 直接当**绘制数**传。
#[test]
fn ground_draw_count_is_the_instance_length_not_the_slot_base() {
    for (file, src) in [
        ("record.rs", include_str!("record.rs")),
        ("frame.rs", include_str!("frame.rs")),
    ] {
        let prod = src.split("#[cfg(test)]").next().unwrap_or(src);
        let code: String = prod
            .lines()
            .filter(|l| {
                let t = l.trim_start();
                !(t.starts_with("//") || t.starts_with("*") || t.starts_with("/*"))
            })
            .collect::<Vec<_>>()
            .join("\n");
        // `draw_mesh_range(.., INSTANCE_COUNT)` 这种"把槽位基准当数量"的写法
        assert!(
            !code.contains("draw_mesh_range(command_buffer, mesh, 0, INSTANCE_COUNT)"),
            "{file} 里又把 `INSTANCE_COUNT` 当**绘制数量**传给 `draw_mesh_range` 了 —— \
             它是槽位基准（65536），而实例场实际只有 18011 个 ⇒ 会多跑 46080 个工作组、\
             读未初始化显存。请用 `near_count`（mesh 路径下就是 `instances.len()`）。"
        );
        // mesh 分支返回的"已上传槽位数"同理
        assert!(
            !code.contains("(INSTANCE_COUNT, 0)"),
            "{file} 里 mesh 路径又按 `INSTANCE_COUNT` 报「已上传槽位数」了 —— \
             那会让主 pass / 阴影 pass / 性能日志分母全部按 65536 走。请用 `self.instances.len()`。"
        );
    }

    // 前置自检（教训 27）：确认扫描面真的读到了文件
    assert!(
        include_str!("frame.rs").contains("fn render("),
        "frame.rs 的扫描面不对"
    );
}

/// 🔴 **主 pass 的 `clear_values` 元素个数必须跟着 render pass 的附件表走。**
///
/// 存在理由（2026-10-17）：外部复核指出 MSAA 关闭时 render pass 仍挂 `resolve_attachments`
/// 且帧缓冲把同一个 `scene_view` 绑两次（违反 VUID-00848 / 内存别名）。我把它改成
/// **TYPE_1 = 只有 [颜色, 深度] 两个附件**，但**忘了同步 `clear_values`** ——
/// 它按附件索引寻址，仍是 3 个 ⇒ 深度附件（现在索引 1）拿到那个 resolve 占位值
/// ⇒ 深度缓冲没清成 1.0 ⇒ **世界全被深度剔除**（实测画面只剩天空色 + HUD + 枪模；
/// 枪模恰好 `depth_test=OFF`，所以它是唯一还看得见的东西）。
///
/// 这是本仓历史上**第二次**同形事故（第一次是 `clear_values` 只有 2 个而附件有 3 个），
/// ⇒ 判据必须是「**两者**都跟着分支走」，而不是只钉其中一处。
///
/// 两处源码都必须含 `TYPE_1` 分支：
/// * `pipelines.rs::init_render_pass` —— 附件表 2/3 个；
/// * `record.rs::record_command_buffer` —— `clear_values` 2/3 个。
#[test]
fn clear_values_count_follows_the_attachment_table() {
    // ① record.rs：clear_values 必须按 MSAA 是否关闭分支
    let rec = include_str!("record.rs");
    let prod = rec.split("#[cfg(test)]").next().unwrap_or(rec);
    let start = prod
        .find("let clear_values")
        .expect("record.rs 里找不到 clear_values 构造（扫描面不对）");
    let tail = &prod[start..];
    let end = tail.find(';').expect("clear_values 没有以分号结束");
    let block = &tail[..end];
    assert!(
        block.contains("TYPE_1"),
        "`clear_values` 没按「MSAA 是否关闭」分支 ⇒ 元素个数会与附件表错配 ⇒ 深度清除值错位"
    );
    assert!(
        block.matches("depth_clear").count() >= 2,
        "`clear_values` 的两条分支都要各放一份深度清除值（实际 {} 处）",
        block.matches("depth_clear").count()
    );

    // ② pipelines.rs：渲染流程也必须按同样条件分支（两附件 / 三附件）
    let pipe = include_str!("pipelines.rs");
    let prod = pipe.split("#[cfg(test)]").next().unwrap_or(pipe);
    let at = prod
        .find("fn init_render_pass")
        .expect("pipelines.rs 里找不到 init_render_pass（扫描面不对）");
    let body = &prod[at..];
    let body = &body[..body.find("fn init_msaa_resources").unwrap_or(body.len())];
    assert!(
        body.contains("TYPE_1"),
        "`init_render_pass` 没有「MSAA 关闭」分支 ⇒ 又会出现 resolve_attachments 挂在 1 采样附件上"
    );

    // ③ 🔴 **三处必须引用同一个唯一真源 `helpers::main_pass_attachment_count`**
    //（2026-10-18 复核建议：只扫 `TYPE_1` 只能验"写了分支"，验不了"两边数字相等"）。
    // 少一处 = 有人加/删附件时另两处不会跟着变 ⇒ 历史事故形态（世界被深度剔除）。
    assert!(
        include_str!("pipelines.rs").contains("main_pass_attachment_count"),
        "`pipelines.rs` 没引用 `main_pass_attachment_count` ⇒ 附件数与帧缓冲 View 数不再是同一真源"
    );
    assert!(
        include_str!("record.rs").contains("main_pass_attachment_count"),
        "`record.rs` 没引用 `main_pass_attachment_count` ⇒ `clear_values` 个数与附件表不再是同一真源"
    );
}

/// 🔴 **"物理设备能不能呈现到这个表面"的判据只能有一份，且不能写死队列族 0。**
///
/// 存在理由（2026-10-15，外部复核指出第 7 条前半，已对着代码确认）：
/// 筛选物理设备时写死查**队列族 0**，而选定设备后查找 `present_queue_family_index`
/// 却是**遍历全部队列族** ⇒ 两处判据不一致 ⇒ **呈现能力落在非 0 号队列族的 GPU
/// 会在筛选阶段被误判成"不支持窗口表面"而直接丢弃**。用户看到的是
/// "找不到可用物理设备"，而**没有任何一条能查的日志**指出原因。
///
/// ⚠️ 判据是源码级的 —— 这条路径要真 GPU 才能跑，本仓的测试没有 headless 设备。
/// 它钉的是那个**具体**的坏写法（`get_physical_device_surface_support(dev, 0, ..)`
/// 直接出现在筛选里），并断言共用判据 `device_supports_present` 确实存在。
#[test]
fn present_support_predicate_is_shared_and_not_hardcoded_to_family_zero() {
    let src = include_str!("device.rs");
    let prod = src.split("#[cfg(test)]").next().unwrap_or(src);
    let code: String = prod
        .lines()
        .filter(|l| {
            let t = l.trim_start();
            !(t.starts_with("//") || t.starts_with("*") || t.starts_with("/*"))
        })
        .collect::<Vec<_>>()
        .join("\n");

    // 共用判据必须在
    assert!(
        code.contains("let device_supports_present ="),
        "device.rs 里找不到 `device_supports_present` —— 筛选与查找又各写各的判据了"
    );
    // 不许再出现"写死队列族 0"的调用（判据内部是 `(0..families.len()).any(..)`，不含这个字面量）
    assert!(
        !code.contains("get_physical_device_surface_support(device, 0,"),
        "device.rs 里又出现写死队列族 0 的呈现支持查询 —— \
         呈现能力在非 0 号队列族的 GPU 会被误判成不支持、直接在筛选阶段丢掉"
    );

    // 前置自检（教训 27）：确认扫描面不是空串
    assert!(
        code.contains("present_queue_family_index"),
        "扫描面不对 —— 连 `present_queue_family_index` 都没扫到"
    );
}

/// 🔴 **`free_memory` 之后必须把字段置空** —— 否则早退路径会二次释放。
///
/// 存在理由（2026-10-15，外部复核指出第 2 条后半，已对着代码确认）：
/// `set_shadow_props` 销毁旧道具阴影缓冲时**只把两个 `VkBuffer` 置了 `null`，
/// 漏了对应的两个 `VkDeviceMemory`**。而紧接着的 `create_host_buffer` 一旦失败就
/// **提前 `return`** ⇒ 字段里留着已释放的句柄，而 `drop.rs` 用 `!= null` 做守卫
/// （`if self.prop_sh_vertex_memory != vk::DeviceMemory::null() { free_memory(..) }`）
/// ⇒ **二次释放（double free）**。
///
/// ⚠️ 这不是"某一行写错了"，而是**一段四件套只清了两件**的形态：
/// `buffer` 清了、`memory` 没清。同批的 `pt_assets.rs` 是**写对了的**
/// （destroy 之后紧跟 `= vk::DeviceMemory::null()`）——
/// ⇒ 又是"同一件事两处实现不一致"。
///
/// 判据：`shadow.rs` 里凡出现 `free_memory`，同一函数的清理段必须把**成对的
/// memory 字段**置空。这里钉的是那个具体的四元组。
#[test]
fn shadow_prop_buffers_null_both_buffer_and_memory_fields() {
    let src = include_str!("shadow.rs");
    let prod = src.split("#[cfg(test)]").next().unwrap_or(src);
    let code: String = prod
        .lines()
        .filter(|l| {
            let t = l.trim_start();
            !(t.starts_with("//") || t.starts_with("*") || t.starts_with("/*"))
        })
        .collect::<Vec<_>>()
        .join("\n");

    for field in [
        "prop_sh_vertex_buffer",
        "prop_sh_vertex_memory",
        "prop_sh_index_buffer",
        "prop_sh_index_memory",
    ] {
        let pat = format!("self.{field} = vk::");
        assert!(
            code.contains(&pat),
            "shadow.rs 里销毁旧道具阴影缓冲后没有把 `{field}` 置空 —— \
             一旦后面的 `create_host_buffer` 失败提前 return，字段里留着已释放的句柄，\
             而 `drop.rs` 用 `!= null` 守卫 ⇒ **二次释放**。\
             （`pt_assets.rs` 同一段是写对的：destroy 之后紧跟 `= vk::DeviceMemory::null()`。）"
        );
    }

    // 前置自检（教训 27）：确认扫描面里确实有 free_memory（否则上面可能扫的是空文件）
    // ⚠️ 释放是在**元组循环**里做的（`for (buf, mem) in [(.., ..), ..]`），
    // 所以自检要钉那个元组列表，而不是「free_memory(某字段)」那种写法
    assert!(
        code.contains("(self.prop_sh_vertex_buffer, self.prop_sh_vertex_memory)"),
        "扫描面不对 —— 连那两个缓冲/内存的元组列表都没扫到"
    );
}

/// 🔴 **`wait_idle_checked()` 必须在"要不要扩容"的判断之前** —— 它保护的是"覆写内容"，不只是"销毁重建"。
///
/// 存在理由（2026-10-15，外部复核指出第 2 条前半，已对着代码确认）：
/// `set_first_person_gun_mesh` 与 `set_props` 原来都只在**扩容分支内**等。
/// 但枪模/道具的顶点索引缓冲都是**单份**的（不按在飞帧分槽），而这两个函数是从
/// `lib.rs` 里 **`renderer.render()` 之前**调用的（render 里才 `wait_for_fences`）
/// ⇒ **上一帧的 GPU 工作可能仍在读这对缓冲时，CPU 就把新数据拷进去了**。
///
/// ⚠️ 2026-09-15 那条注释说明当时已意识到"重建会 destroy 正在被 GPU 使用的 buffer
/// → NVIDIA device lost"，于是把判据改成 `need > capacity`（只增不减）——
/// **但那防的是"销毁"，没防"覆写内容"**：缓冲还活着、内容在变，GPU 读到的是撕裂的
/// 顶点/索引（观感上是切枪/换图瞬间一帧几何错乱），不崩、不报错。
///
/// 判据是**位置比较**：在各自的函数体里，`wait_idle_checked(` 必须出现在
/// `growing` 之前。这条能在 Linux 上跑（纯源码级），而这条路径本身要真 GPU。
#[test]
fn buffer_overwrite_waits_before_deciding_whether_to_grow() {
    let src = include_str!("parts.rs");
    let prod = src.split("#[cfg(test)]").next().unwrap_or(src);

    for fname in ["fn set_first_person_gun_mesh(", "pub(crate) fn set_props("] {
        let start = prod
            .find(fname)
            .unwrap_or_else(|| panic!("parts.rs 里找不到 {fname}"));
        let rest = &prod[start..];
        // 函数体的近似边界：下一个 `    pub(crate) fn ` / `    fn `
        let end = rest[1..]
            .find("\n    pub(crate) fn ")
            .or_else(|| rest[1..].find("\n    fn "))
            .map(|i| i + 1)
            .unwrap_or(rest.len());
        let body = &rest[..end];
        let code: String = body
            .lines()
            .filter(|l| {
                let t = l.trim_start();
                !(t.starts_with("//") || t.starts_with("*") || t.starts_with("/*"))
            })
            .collect::<Vec<_>>()
            .join("\n");

        let wait_at = code
            .find("wait_idle_checked()")
            .unwrap_or_else(|| panic!("{fname} 里找不到 `wait_idle_checked()` —— 覆写单份缓冲前必须等"));
        let grow_at = code
            .find("if growing")
            .unwrap_or_else(|| panic!("{fname} 里找不到 `if growing` —— 判据的锚点变了，请更新"));
        assert!(
            wait_at < grow_at,
            "{fname} 里 `wait_idle_checked()` 出现在 `if growing` **之后** ⇒ \
             又变成「只在扩容时等」了，而单份缓冲的**内容覆写**同样会与在飞帧竞态\
             （切枪/换图瞬间一帧几何撕裂，不崩不报）。"
        );
    }
}

/// 🔴 **光追相关的 buffer usage 位必须按 `rt_enabled` 门控。**
///
/// 存在理由（2026-10-15，外部复核指出第 4 条，已对着代码确认）：
/// 两个位要求设备侧真的启用了对应**特性** ——
/// `SHADER_DEVICE_ADDRESS` 要 `bufferDeviceAddress`，
/// `ACCELERATION_STRUCTURE_BUILD_INPUT_READ_ONLY_KHR` 要 `VK_KHR_acceleration_structure`；
/// 而 `device.rs` 是按 `rt_available` **条件启用**的。
/// 原来 `set_props` 创建道具缓冲时**无条件**传这两个位 ⇒ 无光追设备上：
/// * 验证层必报 VUID；
/// * 严格驱动拒绝分配 ⇒ `create_host_buffer` 失败 ⇒ **整座城市的 GLB 道具静默消失**
///   （调用点是 `log::error!` + return，不 panic）。
///
/// ⚠️ 判据要**双向**：既要断言 `rt_enabled=false` 时**没有**那两个位，
/// 也要断言 `true` 时**有**（否则一个"永远不传"的实现也能通过），
/// 还要断言基础位（VERTEX/INDEX/STORAGE）始终在 —— 少了它们道具根本画不出来。
#[test]
fn prop_buffer_usage_is_gated_on_runtime_rt_availability() {
    use vk::BufferUsageFlags as U;

    for (name, off) in [
        ("顶点", Renderer::prop_vertex_usage(false)),
        ("索引", Renderer::prop_index_usage(false)),
    ] {
        assert!(
            !off.contains(U::SHADER_DEVICE_ADDRESS),
            "{name}缓冲：无光追时不该申请 SHADER_DEVICE_ADDRESS（设备侧没启用该特性）"
        );
        assert!(
            !off.contains(U::ACCELERATION_STRUCTURE_BUILD_INPUT_READ_ONLY_KHR),
            "{name}缓冲：无光追时不该申请 AS 构建输入位（扩展都没启用）"
        );
        // 基础位始终要在 —— 少了它们道具根本画不出来（这条防"门控过头"）
        assert!(
            off.contains(U::STORAGE_BUFFER),
            "{name}缓冲：STORAGE_BUFFER 与光追无关（PT 当 albedo 读），必须始终保留"
        );
    }
    assert!(Renderer::prop_vertex_usage(false).contains(U::VERTEX_BUFFER));
    assert!(Renderer::prop_index_usage(false).contains(U::INDEX_BUFFER));

    // 反向：有光追时两个位都要在（否则 RT 的 BLAS 构建拿不到设备地址）
    for (name, on) in [
        ("顶点", Renderer::prop_vertex_usage(true)),
        ("索引", Renderer::prop_index_usage(true)),
    ] {
        assert!(
            on.contains(U::SHADER_DEVICE_ADDRESS),
            "{name}缓冲：有光追时必须申请 SHADER_DEVICE_ADDRESS"
        );
        assert!(
            on.contains(U::ACCELERATION_STRUCTURE_BUILD_INPUT_READ_ONLY_KHR),
            "{name}缓冲：有光追时必须申请 AS 构建输入位"
        );
    }
}

/// 🔴 **阴影 pass 里的自发光：既要按动静分流门控，几何也要跟主 pass 一致（球体）。**
///
/// 存在理由（2026-10-15，外部复核指出第 5 条，已对着代码确认）：
///
/// **① 漏门控**：`record_shadow_pass` 里 marker 走 `draw_static`、NPC/士兵走 `draw_dynamic`，
/// **只有自发光一个门控都没有** ⇒ 静态阴影图默认每 **30 帧**才重画一次，
/// 第 30k 帧那一刻场上的枪口焰/爆炸会被画进静态图，
/// **接下来 29 帧作为静止的方块黑影钉在地上**。自发光是瞬态的 ⇒ 归 `draw_dynamic`。
///
/// **② 几何不一致**：主 pass 2026-08-15 就改成了 `sphere_vertex_buffer`
/// （注释：「改用 UV 球体几何（爆炸球形扩散，不再是一整块立方体）」），
/// **而阴影 pass 没跟着改** ⇒ 同一个"自发光几何"两处两份实现、一处改了另一处没改 ——
/// 表现是主画面是球形火光、它投在地上的影子却是方块。
///
/// 判据是源码级的（这条路径要真 GPU 跑一帧才看得到），钉的就是这两点。
#[test]
fn shadow_pass_emissive_is_gated_and_uses_the_same_geometry_as_the_main_pass() {
    let src = include_str!("shadow.rs");
    let prod = src.split("#[cfg(test)]").next().unwrap_or(src);
    let code: String = prod
        .lines()
        .filter(|l| {
            let t = l.trim_start();
            !(t.starts_with("//") || t.starts_with("*") || t.starts_with("/*"))
        })
        .collect::<Vec<_>>()
        .join("\n");

    // ① 门控：两个 count 都要经过 draw_dynamic
    for field in ["last_emissive_near", "last_emissive_far"] {
        let gated = format!("if draw_dynamic {{ self.{field} }} else {{ 0 }}");
        assert!(
            code.contains(&gated),
            "shadow.rs 里 `{field}` 没有按 `draw_dynamic` 门控 —— 自发光是**瞬态**的，\
             画进静态阴影图（默认每 30 帧才重画）会变成钉在地上 29 帧的方块黑影"
        );
    }

    // ② 几何：近档自发光必须用球体（与主 pass 一致）
    assert!(
        code.contains("self.sphere_index_count"),
        "shadow.rs 里的自发光近档没有用球体几何 —— 主 pass 2026-08-15 就改成了 \
         `sphere_vertex_buffer`（爆炸球形扩散），阴影这边没跟着改的话，\
         主画面是球、影子是方块"
    );

    // 前置自检（教训 27）：确认扫描面不是空串
    assert!(
        code.contains("fn record_shadow_pass"),
        "扫描面不对 —— 连 `record_shadow_pass` 都没扫到"
    );
}

/// 🔴 **PT 的场景指纹只能在重建【成功之后】提交。**
///
/// 存在理由（2026-10-15，外部复核指出第 8 条前半，已对着代码确认）：
/// `pt_set_scene_markers` 原来把 `pt_scene_sig` / `pt_prop_key` 写在**重建之前**，
/// 而失败路径只回滚 `pt_resident`、**没有回滚指纹** ⇒ 一次 `build_pt_as` 失败之后，
/// 下一帧算出**同样的** `sig`/`prop_key` ⇒ 判据 `sig == self.pt_scene_sig` 恒真 ⇒
/// **永远短路、再也不重建**；而 `pt_resident` 里是恢复回来的旧资产 ——
/// 它的设备地址指向的 `prop_vertex_buffer` 可能已被 `set_props` 销毁
/// ⇒ **悬空设备地址**（不崩不报，画面默默错）。
///
/// ⚠️ 这类"**缓存在成功后提交**"的不变式在别处也成立（换图 / 道具重建 / upload 的
/// `marker_slot_version`），本判据只钉 PT 这一处。
#[test]
fn pt_scene_fingerprint_is_committed_only_after_a_successful_rebuild() {
    let src = include_str!("pt_render.rs");
    let prod = src.split("#[cfg(test)]").next().unwrap_or(src);
    let start = prod
        .find("pub(crate) fn pt_set_scene_markers(")
        .expect("pt_render.rs 里找不到 pt_set_scene_markers");
    let rest = &prod[start..];
    let end = rest[1..]
        .find("\n    pub(crate) fn ")
        .or_else(|| rest[1..].find("\n    fn "))
        .map(|i| i + 1)
        .unwrap_or(rest.len());
    let body = &rest[..end];
    let code: String = body
        .lines()
        .filter(|l| {
            let t = l.trim_start();
            !(t.starts_with("//") || t.starts_with("*") || t.starts_with("/*"))
        })
        .collect::<Vec<_>>()
        .join("\n");

    let first_sig_write = code
        .find("self.pt_scene_sig = sig;")
        .expect("找不到 `self.pt_scene_sig = sig;` —— 判据的锚点变了，请更新");
    let branch_at = code
        .find("if props_changed {")
        .expect("找不到 `if props_changed {` —— 判据的锚点变了，请更新");
    assert!(
        first_sig_write > branch_at,
        "`self.pt_scene_sig = sig;` 出现在 `if props_changed {{` **之前** ⇒ \
         又变成「重建前就提交指纹」了：失败路径回滚了资源却没回滚指纹 ⇒ \
         下一帧判据恒真 ⇒ **永远不再重建**，而残留资产引用的旧道具缓冲可能已被销毁 \
         （悬空设备地址，不崩不报）。指纹必须在**每条成功路径的末尾**提交。"
    );
    // 两条成功路径都提交（少一条 = 那条路径会无限重建）
    assert_eq!(
        code.matches("self.pt_scene_sig = sig;").count(),
        2,
        "两条成功路径（道具变了 / 只换场景）都要提交指纹 —— 只提交一条的话，\
         另一条会每帧都判「该重建」而白重建"
    );

    // 前置自检（教训 27）
    assert!(
        code.contains("build_pt_as"),
        "扫描面不对 —— 连 `build_pt_as` 都没扫到"
    );
}

/// 🔴 **写进描述符集的 Buffer 句柄不许是 null —— 三处绑定必须同一条判据。**
///
/// 存在理由（2026-10-15，外部复核指出第 8 条后半，已对着代码确认）：
/// 同一文件里 `init_pt_resident` 与 `run_pt_view` 写的都是
/// `prop_attr_tris > 0 && prop_attr_buf != vk::Buffer::null()`，
/// **只有 `pt_refresh_dset` 漏了 `!= null`** ⇒ `set_props` 销毁过 `prop_attr_buf`
/// 之后若 `prop_tris > 0`，就朝描述符集里写一个 **NULL 句柄**
/// ⇒ VUID（`VkWriteDescriptorSet` 的 buffer 为 null）+ 未定义行为。
///
/// ⇒ 判据 = **凡在 `pt_assets.rs` 里选择 `prop_attr_buf` 作为 binding 4 的表达式，
/// 都必须带 `!= vk::Buffer::null()`**。
#[test]
fn every_prop_attr_descriptor_binding_guards_against_a_null_handle() {
    let src = include_str!("pt_assets.rs");
    let prod = src.split("#[cfg(test)]").next().unwrap_or(src);
    let code: String = prod
        .lines()
        .filter(|l| {
            let t = l.trim_start();
            !(t.starts_with("//") || t.starts_with("*") || t.starts_with("/*"))
        })
        .collect::<Vec<_>>()
        .join("\n");

    // 每一处"条件选 prop_attr_buf"的表达式
    let mut checked = 0usize;
    for (i, line) in code.lines().enumerate() {
        if !line.contains("self.prop_attr_buf") {
            continue;
        }
        // 只看"作为值被选中"的那种行（含 `if`）
        if !line.contains("if ") {
            continue;
        }
        checked += 1;
        assert!(
            line.contains("vk::Buffer::null()"),
            "pt_assets.rs 第 {} 行把 `self.prop_attr_buf` 当描述符缓冲选中，\
             却没带 `!= vk::Buffer::null()` 守卫 ⇒ `set_props` 销毁过它之后会朝\
             描述符集里写 NULL 句柄（VUID + 未定义行为）：{}",
            i + 1,
            line.trim()
        );
    }
    assert!(
        checked >= 2,
        "只找到 {checked} 处「条件选 prop_attr_buf」的表达式 —— 判据的扫描面不对\
         （预期至少 2 处：`init_pt_resident` 与 `pt_refresh_dset`）"
    );
}

#[cfg(test)]
mod ground_field_tests {
    use crate::engine::renderer::geometry::build_ground_field;

    /// 丘陵区不铺砖 + 内外双密度 + 与地形同源 ——（2026-10-22 远景条纹修复的**离线判据**）。
    ///
    /// 这条改动是"条纹 2.45 → 0.80（−67%）、实例 19456 → 18011"的依据，原先只能靠截图量；
    /// 现在把地面场的**纯数据生成**抽成 `build_ground_field()`，判据可以离线把三件事钉死：
    /// ① 总数 = 内圈 4096 + 外圈 13915（= 15360 − 丘陵跳过 1445）；② 每一格都在平地；
    /// ③ 每格高度与地形同源（`y = h + 0.05`）。
    /// 反向验证：删掉 `build_ground_field` 里的 `if h > 0.05 { return; }` ⇒ 本判据红。
    #[test]
    fn ground_field_skips_hills_and_keeps_double_density() {
        let f = build_ground_field();
        assert_eq!(f.instances.len(), f.radii.len());
        assert_eq!(f.instances.len(), f.centers_x.len());
        assert_eq!(f.instances.len(), f.centers_z.len());
        // ① 数量：内圈 ±64m 全平 ⇒ 4096 个 2m 格一个都不能少；余下都是 4m 外圈
        assert_eq!(
            f.instances.len(),
            18011,
            "地面实例数变了：内圈 4096 + 外圈 13915 = 18011（外圈跳过丘陵 1445 格）"
        );
        let sqrt2 = 2.0f32.sqrt();
        let inner = f.radii.iter().filter(|r| ((**r) - sqrt2).abs() < 1e-5).count();
        let outer = f.radii.iter().filter(|r| ((**r) - 2.0 * sqrt2).abs() < 1e-5).count();
        assert_eq!(inner, 4096, "内圈 2m 细格数应为 4096");
        assert_eq!(outer, 13915, "外圈 4m 格数应为 13915（15360 − 丘陵区 1445）");
        // ② 每格都在平地上、高度与地形同源、覆盖不越界
        for i in 0..f.instances.len() {
            let (x, z, y) = (f.centers_x[i], f.centers_z[i], f.centers_y[i]);
            let h = crate::engine::renderer::terrain_height(x, z);
            assert!(
                h <= 0.05,
                "第 {i} 格 @({x:.1},{z:.1}) 落在丘陵区 h={h:.2}m —— 丘陵区必须交给地形网格"
            );
            assert!(
                (y - (h + 0.05)).abs() < 1e-6,
                "第 {i} 格高度 y={y:.3} 与地形 {h:.3}+0.05 不同源"
            );
            assert!(
                x.abs() <= 256.0 && z.abs() <= 256.0,
                "第 {i} 格越出 ±256m 覆盖范围：({x:.1},{z:.1})"
            );
        }
        // ③ 覆盖范围：最外格中心 = ±254m（256 − 4m 格的半格）
        let max_abs = f
            .centers_x
            .iter()
            .zip(&f.centers_z)
            .map(|(x, z)| x.abs().max(z.abs()))
            .fold(0.0f32, f32::max);
        assert!(
            (max_abs - 254.0).abs() < 1e-3,
            "最外格中心应在 ±254m（=256−2），实际 {max_abs}"
        );
        // ④ 确定性：同一进程内两次生成逐位相同（否则剔除/阴影会出现帧间抖动）
        let g = build_ground_field();
        assert_eq!(f.instances.len(), g.instances.len());
        assert_eq!(f.instances[0].model, g.instances[0].model);
        let last = f.instances.len() - 1;
        assert_eq!(f.instances[last].model, g.instances[last].model);
    }

    /// 地形下沉量随半径淡出：平坦区 0.35m（让位给地面砖、防 z-fight），丘陵区 0（真实高度）。
    /// 反向验证：把 `terrain_render_sink` 改成返回常数 ⇒ 本判据红。
    #[test]
    fn terrain_render_sink_fades_out_with_radius() {
        let flat = crate::engine::renderer::TERRAIN_FLAT_RADIUS;
        let sink = crate::engine::renderer::terrain_render_sink;
        let full = crate::engine::renderer::TERRAIN_RENDER_SINK;
        assert!((sink(0.0, 0.0) - full).abs() < 1e-6, "原点必须完全下沉");
        assert!((sink(flat - 1.0, 0.0) - full).abs() < 1e-6, "平坦区内必须保持全沉");
        assert!(
            sink(flat + 20.0, 0.0).abs() < 1e-6,
            "20m 过渡带之外必须完全不沉（丘陵区回到真实高度）"
        );
        assert!(sink(flat + 200.0, -150.0).abs() < 1e-6);
        // 过渡带内单调不增
        let mut prev = sink(flat, 0.0);
        for k in 1..=20 {
            let cur = sink(flat + k as f32, 0.0);
            assert!(cur <= prev + 1e-6, "下沉量应随半径单调减小");
            prev = cur;
        }
    }
}

#[cfg(test)]
mod headless_capture_tests {
    use crate::engine::renderer::{parse_headless_size, pt_split_rect, swapchain_final_layout};

    /// 无窗口离屏取值解析：缺省 1280×720、`WxH`/`W*H` 均可、越界夹紧。
    /// 反向验证：把缺省改成别的值、或去掉 clamp ⇒ 本判据红。
    #[test]
    fn parse_headless_size_clamps_and_falls_back() {
        assert_eq!(parse_headless_size(None), (1280, 720));
        assert_eq!(parse_headless_size(Some("")), (1280, 720));
        assert_eq!(parse_headless_size(Some("garbage")), (1280, 720));
        assert_eq!(parse_headless_size(Some("1920x1080")), (1920, 1080));
        assert_eq!(parse_headless_size(Some(" 960X540 ")), (960, 540));
        assert_eq!(parse_headless_size(Some("800*600")), (800, 600));
        // 夹紧：太小 → 下限；太大 → 上限
        assert_eq!(parse_headless_size(Some("1x1")), (320, 180));
        assert_eq!(parse_headless_size(Some("99999x99999")), (8192, 8192));
        // 只解析出宽、高非法 ⇒ 整体回退缺省（不允许半个尺寸）
        assert_eq!(parse_headless_size(Some("800x")), (1280, 720));
        assert_eq!(parse_headless_size(Some("axb")), (1280, 720));
    }

    /// 交换链图像本帧的落点布局：正常必须是 PRESENT_SRC_KHR；离屏必须是 TRANSFER_SRC_OPTIMAL。
    ///
    /// 🔴 这条防的是"离屏图像被摆成 PRESENT_SRC_KHR"——Vulkan 只允许换链图像用那个布局，
    /// 用了就是验证层错误；而且截图读回正好从 TRANSFER_SRC 拷，两处必须同源。
    #[test]
    fn final_layout_matches_present_mode() {
        assert_eq!(
            swapchain_final_layout(false),
            ash::vk::ImageLayout::PRESENT_SRC_KHR
        );
        assert_eq!(
            swapchain_final_layout(true),
            ash::vk::ImageLayout::TRANSFER_SRC_OPTIMAL
        );
    }

    /// 🔴 第 20 批（PT/光栅分屏对比 `RV3D_PT_SPLIT`）：blit 的源/目标右边界按比例裁剪、不压扁，
    /// 且全部取自活参数（非默认尺寸也要对，禁止写死 2560x1600）。
    ///
    /// 反向验证：把 `helpers.rs` 里 `let dst = if true { // pt_split_fraction` 改成 `if false {`
    /// ⇒ dst 恒 0（不覆盖），半屏断言红。
    #[test]
    fn pt_split_rect_keeps_aspect_and_clamps() {
        // 缺省/整屏：两个 x1 = 全宽（旧的整帧 PT 行为）
        assert_eq!(pt_split_rect(640, 1280, 1.0), (640, 1280));
        // 半屏：目标 640，源同比例取 320（不压扁）
        assert_eq!(pt_split_rect(640, 1280, 0.5), (320, 640));
        // 非默认尺寸 + 奇数取整
        assert_eq!(pt_split_rect(1920, 1366, 0.5), (960, 683));
        assert_eq!(pt_split_rect(2560, 1600, 0.25), (640, 400));
        // 0 / 负 / 非有限 / 退化尺寸
        assert_eq!(pt_split_rect(640, 1280, 0.0).1, 0);
        assert_eq!(pt_split_rect(640, 1280, -1.0).1, 0);
        assert_eq!(pt_split_rect(640, 1280, 2.0), (640, 1280));
        assert_eq!(pt_split_rect(640, 1280, f32::NAN), (640, 1280));
        assert_eq!(pt_split_rect(0, 1280, 0.5), (0, 0));
    }
}

#[cfg(test)]
mod ssao_quality_tests {
    use super::*;

    /// SSAO 在 LOW 画质档关闭、MEDIUM/HIGH 开启，且显式关闭优先。
    /// 反向验证：把 `ssao_should_run` 改成 `enabled` ⇒ 本判据红（LOW 那条会失败）。
    #[test]
    fn ssao_runs_except_on_low_quality() {
        assert!(ssao_should_run(true, QualityPreset::Medium));
        assert!(ssao_should_run(true, QualityPreset::High));
        assert!(
            !ssao_should_run(true, QualityPreset::Low),
            "LOW 档必须关闭 SSAO（性能档位约定）"
        );
        assert!(!ssao_should_run(false, QualityPreset::High));
        assert!(!ssao_should_run(false, QualityPreset::Low));
    }

    /// 🔴 **MSAA 关闭时 SSAO 必须关**：`depth_resolve_*` 只在 `use_depth_resolve` 为真时创建，
    /// 而 `init_ssao` 会索引 `depth_resolve_views[i]` ⇒ 少了 MSAA 门控，`RV3D_MSAA=1`
    /// 启动即 `index out of bounds`（2026-12-15 实测复现，`ssao.rs:172`）。
    ///
    /// 反向验证：把 `ssao_should_enable` 里的 `use_depth_resolve(...)` 改成只用
    /// `depth_resolve_available` ⇒ 下面 MSAA=TYPE_1 的两条断言变红。
    #[test]
    fn ssao_requires_msaa_and_depth_resolve() {
        use vk::SampleCountFlags as S;
        assert!(ssao_should_enable(true, S::TYPE_4, None));
        assert!(ssao_should_enable(true, S::TYPE_2, Some("1")));
        assert!(
            !ssao_should_enable(true, S::TYPE_1, None),
            "MSAA 关闭时没有 depth_resolve 附件 ⇒ SSAO 必须关（否则 init_ssao 越界 panic）"
        );
        assert!(!ssao_should_enable(true, S::TYPE_1, Some("1")));
        assert!(
            !ssao_should_enable(false, S::TYPE_4, None),
            "设备不支持 depth resolve 时必须关"
        );
        assert!(
            !ssao_should_enable(true, S::TYPE_4, Some("0")),
            "RV3D_SSAO=0 必须关"
        );
    }

    /// SSAO 强度随画质档递增，且 LOW 为 0；反向验证：把 High 改成 0.45 ⇒ 本判据红。
    #[test]
    fn ssao_strength_tracks_quality() {
        assert_eq!(ssao_strength_for(QualityPreset::Low), 0.0);
        assert!((ssao_strength_for(QualityPreset::Medium) - 0.45).abs() < 1e-6);
        assert!((ssao_strength_for(QualityPreset::High) - 0.75).abs() < 1e-6);
        assert!(
            ssao_strength_for(QualityPreset::High) > ssao_strength_for(QualityPreset::Medium),
            "HIGH 的 SSAO 必须比 MEDIUM 强"
        );
    }

    /// SSCS push 布局必须与着色器字段逐项对应（48 B = params + aux + aux2）。
    /// 反向验证：删掉 build.rs 里的 `aux2` ⇒ 红。
    #[test]
    fn ssao_push_declares_contact_shadow_fields() {
        let src = std::fs::read_to_string("build.rs").expect("读 build.rs");
        assert!(src.contains("struct SsaoPush"), "着色器里没有 SsaoPush");
        assert!(src.contains("aux: vec4<f32>"), "缺少 aux（半 FOV/宽高比/光向）");
        assert!(src.contains("aux2: vec4<f32>"), "缺少 aux2（光向 z/行进/步数/偏置）");
        assert!(src.contains("aux3: vec4<f32>"), "缺少 aux3（接触阴影强度）");
        assert!(
            src.contains("occ / wsum) - strength * cs"),
            "合成式里没有接触阴影项 cs"
        );
        assert_eq!(std::mem::size_of::<[f32; 16]>(), 64, "push 尺寸应为 64 B");
    }

    /// 接触阴影强度按画质档：LOW 0（整体不跑 SSAO）、MEDIUM 0.30、HIGH 0.45。
    /// 反向验证：把 HIGH 改成 0.0 ⇒ 红。
    #[test]
    fn ssao_contact_strength_tracks_quality() {
        assert_eq!(super::helpers::ssao_contact_strength_for(QualityPreset::Low), 0.0);
        assert!((super::helpers::ssao_contact_strength_for(QualityPreset::Medium) - 0.30).abs() < 1e-6);
        assert!((super::helpers::ssao_contact_strength_for(QualityPreset::High) - 0.45).abs() < 1e-6);
    }
}


/// 🔴 **路面标线的边沿必须是"像素空间"的**（2026-11-20 实测修复）。
///
/// 存在理由：原来的过渡是 `smoothstep(0.10, 0.22, across)` —— 0.12 m 放在**世界空间**。
/// 而 1.7 m 眼高、2.5 m 外的一条 0.2 m 宽车道线，0.10 m 在屏幕上约 **44 像素**
/// ⇒ 近处标线糊成一片奶油色糊斑（远看反而像锐的，观感很怪）。
/// 改成 `±fwidth(across)` 的 1~2 像素过渡后：近景 Laplacian **+4.7%**，
/// 目视从"糊斑"变成"清晰白色车道线"，且线细到亚像素时 `aa` 自动变大 ⇒ 不闪、不出横向条纹。
///
/// 这条判据守的是"过渡宽度必须随像素尺度走"。谁把它改回固定世界宽度，这里立刻红。
#[test]
fn road_marking_edge_is_antialiased_in_pixel_space() {
    let src = include_str!("../../../build.rs");
    assert!(
        src.contains("let aa = max(fwidth(across), 0.002);"),
        "标线边沿没有从 `fwidth(across)` 取像素尺度 ⇒ 近处会重新糊成一片"
    );
    assert!(
        src.contains("smoothstep(0.10 - aa, 0.10 + aa, across)"),
        "中心虚线没有用 aa 收缩过渡"
    );
    assert!(
        src.contains("smoothstep(0.10 - aa, 0.10 + aa, abs(across - 3.4))"),
        "车道边线没有用 aa 收缩过渡"
    );
    // 反向：旧的固定世界宽度写法不许回来
    assert!(
        !src.contains("smoothstep(0.10, 0.22, across)"),
        "旧的固定世界宽度过渡（0.10..0.22 m）又出现了 —— 那正是「近处糊」的根因"
    );
    assert!(
        !src.contains("smoothstep(0.10, 0.20, abs(across - 3.4))"),
        "旧的固定世界宽度过渡（车道边线）又出现了"
    );
}


/// 🔴 **整个可玩区都在 y=0 的平地上** —— 这是"回滚重放不需要坡度项"的前提（2026-11-20）。
///
/// 背景：`net::game::replay_pending`（客户端回滚重放）用的是**纯水平步进**
/// `step_player_position`，它**不改 y**。这与本地玩家的 `player_body` 物理
/// （跳跃/坡度/台阶/支撑面）并不是同一个模型 —— 那么重放凭什么还能当参照？
///
/// 答案就在这条判据里：`TERRAIN_FLAT_RADIUS = 230` 而城市外缘在 **±222** 内
/// （见 `renderer.rs:112` 的注释）⇒ **可玩范围内地形恒为 y=0**，坡度项恒等于 0，
/// 于是"缺坡度"这件事在可玩区里不会产生任何偏差。
///
/// ⇒ 如果以后把平坦区改小（或把城市扩到 230 以外），**重放就不再精确**，
/// 到时必须给 `step_player_position` 补坡度/支撑面项。这条判据就是那个"哨兵"。
///
/// 反向验证：把 `TERRAIN_FLAT_RADIUS` 改成 200 ⇒ 立刻红。
#[test]
fn play_area_terrain_is_flat_so_replay_needs_no_slope_term() {
    const PLAY_HALF: f32 = 222.0; // 城市外缘（含四角）
    let mut worst = 0.0f32;
    let mut worst_at = (0.0f32, 0.0f32);
    // 网格采样：步长 11 m，四角与边界都覆盖到（不是只测中心）
    let mut x = -PLAY_HALF;
    while x <= PLAY_HALF {
        let mut z = -PLAY_HALF;
        while z <= PLAY_HALF {
            let h = terrain_height(x, z);
            if h.abs() > worst {
                worst = h.abs();
                worst_at = (x, z);
            }
            z += 11.0;
        }
        x += 11.0;
    }
    assert!(
        worst == 0.0,
        "可玩区 (±{PLAY_HALF} m) 内地形必须恒为 y=0，实测最大 |h| = {worst} @({}, {}) —— \
         一旦不为 0，`replay_pending` 的纯水平步进就不再精确，必须同步补坡度/支撑面项",
        worst_at.0,
        worst_at.1
    );
    // 边界外必须有起伏，否则这条判据在"整张图都被压平"时也会绿（= 恒真）
    assert!(
        terrain_height(300.0, 300.0).abs() > 0.0 || terrain_height(260.0, 0.0).abs() > 0.0,
        "平坦区外应当有丘陵起伏，否则本条判据恒真（无法区分\"真的平坦\"与\"到处都平\"）"
    );
}


/// 🔴 **分桶剔除的余量必须足够大**（2026-11-21，用户实机截图："画面边缘剔除过头"）。
///
/// 症状：转视角时几何在**屏幕左右边缘**整块跳进跳出。
/// 取证（无头 A/B，`RV3D_NO_BIN_CULL=1` 当真值，1280×800，三点机位）：
///
/// | 道具桶余量 | 与"无剔除"总差异 | **右 15% 边缘** |
/// |---|---|---|
/// | 2 m | 1.99% | **12.27%** |
/// | 6 m | 1.99% | 12.27% |
/// | 12 m | 2.00% | 12.27% |
/// | 30 m | 0.04% | **0.00%** |
///
/// ⇒ 差异**只出现在边缘**，且要 **>12 m** 才消失：被剔掉的桶其**中心离侧平面十几米**，
/// 而桶里仍有几何在画面内 ⇒ 桶剔除球的半径**低估了实际绘制的几何范围**。
/// 最可能的原因：剔除用主 LOD 集的 `prop_bins`，而远处桶是用 `lod_sets[1]/[2]` 的缓冲画的，
/// 两套 LOD 的 AABB 不同（`tree_oak` 5.54 → `tree_oak_lod1` **5.65**，代理反而更宽）。
///
/// 正确解法 = 按 bin 下标取**所有 LOD 集 AABB 的并集**当剔除球（那样余量可退回 2~10 m）。
/// 在做到那一步之前，先把实测足够的余量**钉死**，禁止有人为了省 draw call 把它调小。
///
/// 反向验证：把 30.0 改回 2.0 ⇒ 立刻红。
#[test]
fn prop_bin_cull_margin_covers_lod_extent_mismatch() {
    let src = include_str!("record.rs");
    assert!(
        src.contains("bin_visible(bin, &self.frame_frustum, 30.0)"),
        "道具桶剔除余量必须是 30.0（实测 2/6/12 全部留下 12% 的边缘剔除裂缝）"
    );
    assert!(
        src.contains("bin_visible(bin, &self.frame_frustum, 10.0)"),
        "chunk 剔除余量必须是 10.0（一块 40m 见方，余量太小会整块跳进跳出）"
    );
    // 防止有人只改一处：两个余量不能在源码里变成同一个数（那意味着其中一条被误改）
    let props = src.matches("frame_frustum, 30.0").count();
    let chunks = src.matches("frame_frustum, 10.0").count();
    assert_eq!(props, 1, "道具桶余量应恰好出现在 1 处，实际 {props}");
    assert_eq!(chunks, 1, "chunk 余量应恰好出现在 1 处，实际 {chunks}");
}


/// 🔴 **结构性 marker 不许被"整类跳过"**（2026-11-21，用户实机截图："很多根本看不见物品，
/// 但是就是有碰撞箱的东西"）。
///
/// 两个叠加的开关曾让 **483 件**结构性碰撞体一个像素都不画：
/// ① `chunks_on` 只要 `assets/city_chunks/` 目录存在就为真 ⇒ `no_markers` ⇒ marker 全关
///    （而那批 chunk 只有 10 块 / 364 KB，与当前城市**不同步**）；
/// ② `skip_building` 把 `kind == Building` **一律**跳过 —— 但边界围墙、住宅围合墙、
///    中央隔离带、广场台基都是 Building 类**且没有 GLB 替代物**。
///
/// 实测（临时诊断）：`props=454`、`Building` 类碰撞件 **679**，其中**只有 196 件有 GLB**，
/// 剩下 **483 件从未被画**。修法 = chunk 改显式 opt-in + 只跳过"确无 GLB 替代"的建筑盒。
///
/// 这条判据钉的是**两条修复语句本身**：谁把它们删掉/放宽，立刻红。
/// 反向验证：把 `RV3D_CITY_CHUNKS` 改回"目录存在即启用" ⇒ 红。
#[test]
fn structural_markers_are_not_skipped_wholesale() {
    let src = include_str!("../../app_render.rs");
    // ① chunk 必须是显式 opt-in（不能只凭目录存在）
    assert!(
        src.contains("fn city_chunks_enabled()")
            && src.contains("flag(\"RV3D_CITY_CHUNKS\")"),
        "city_chunks_enabled() 必须要求显式 RV3D_CITY_CHUNKS=1；\
         只凭 assets/city_chunks 目录存在就启用会让 1230 件 marker 全关"
    );
    // ② 跳过条件必须带"确无 GLB 替代"的判断，不能只有 kind 判据
    assert!(
        src.contains("has_glb_counterpart"),
        "Building marker 的跳过条件必须用 has_glb_counterpart 判断该处确实有 GLB，\
         否则没有 GLB 的围墙/隔离带会被一起跳过（隐形但能撞）"
    );
    // ③ **marker 侧那一行必须走这个判据**（只定义不使用是最常见的"改了等于没改"）。
    //    精确到语句：任何人把它换回"目录存在即启用"，这条立刻红。
    assert!(
        src.contains("let no_markers = Self::city_chunks_enabled()"),
        "marker 侧的 no_markers 必须由 city_chunks_enabled() 决定；\
         换回 std::path::Path::new(\"assets/city_chunks\").is_dir() 会让 1230 件 marker 在默认配置下全关"
    );
    let uses = src.matches("city_chunks_enabled()").count();
    assert!(
        uses >= 3,
        "city_chunks_enabled() 应被 定义 1 次 + marker 侧/加载侧各调用 1 次，实际出现 {uses} 次"
    );
}


/// 🔴 **爆炸四层的尺寸上限**（2026-11-21，用户实机截图："爆炸是个巨大的橙色多面体"）。
///
/// `GRENADE_EXPLOSION_RADIUS = 8`，而 marker 球模板半幅是 1.0 ⇒ **缩放系数直接就是米**。
/// 旧值 `r*(0.2+1.2t)` 在 t=1 时半径到 **11.2 m（直径 22 m）**、冲击波环到 **16 m（直径 32 m）**，
/// 且自发光路径没有 alpha（`tint.w` 是"火/烟"分支选择器）⇒ 一块**不透明**的巨大橙色多面体，
/// 大半埋在地下、露出的穹顶占满画面。
///
/// 实测（同一把尺子，关掉震屏干扰后的 `RV3D_BOOM_NO_SHAKE=1`）：
/// 改动像素 **56.87% → 3.51%**（屏幕占用降到 1/16）。
///
/// 这条判据把四层的**首项系数**钉住：谁把它们调大回去，立刻红。
/// 反向验证：把 `0.05 + 0.10` 改回 `0.2 + 1.2` ⇒ 红。
#[test]
fn explosion_layers_stay_small() {
    let src = include_str!("../../app_render.rs");
    let must = [
        ("let fb_s = r * (0.05 + 0.10 * fireball_t);", "火球核"),
        ("let ring_s = r * (0.08 + 0.15 * t);", "冲击波环"),
        ("let col_h = 0.55 + 0.55 * t;", "火柱"),
        ("let smoke_s = r * (0.06 + 0.16 * t);", "烟柱"),
    ];
    for (line, name) in must {
        assert!(
            src.contains(line),
            "{name}的尺寸表达式必须是「{line}」—— 调大会让爆炸重新变成占满屏幕的橙色多面体\
             （实测 56.87% 画面 vs 现在的 3.51%）"
        );
    }
    // 语义上界：任何一层都不许再出现 >= 1.0 的"乘基本半径"项（那就是过去的 22m 球）
    for bad in ["(0.2 + 1.2 * fireball_t)", "(0.4 + 1.6 * t)"] {
        assert!(
            !src.contains(bad),
            "旧的超大尺寸「{bad}」不允许回来（半径会到 11~16 m，直径 22~32 m）"
        );
    }
}

/// 🔴 GPU 骨骼变换第 2 步：已知姿势上传到固定上限存储缓冲后，缓冲区矩阵必须与 CPU 期望逐元素匹配（误差 < 1e-6），
/// 且缓冲总字节数必须按上限常量 `SOLDIER_JOINT_BUF_BYTES` 分配，而不是当前人数或关节数。
#[test]
fn soldier_joint_buffer_matches_cpu_pose_and_allocates_at_max_capacity() {
    use glam::{Mat4, Quat, Vec3};

    // 确认生产分配代码按 SOLDIER_JOINT_BUF_BYTES 固定上限申请缓冲
    let inst_src = include_str!("instances.rs");
    let fn_idx = inst_src
        .find("fn init_soldier_joint_buffers(")
        .expect("找不到 init_soldier_joint_buffers");
    let fn_body = &inst_src[fn_idx..];
    assert!(
        fn_body.contains("let size = SOLDIER_JOINT_BUF_BYTES;"),
        "关节矩阵缓冲大小必须来自 SOLDIER_JOINT_BUF_BYTES 固定上限"
    );
    assert_eq!(
        SOLDIER_JOINT_BUF_BYTES,
        MAX_SOLDIER_INSTANCES as u64 * MAX_SOLDIER_JOINTS as u64 * 64
    );

    let mut gpu_buf = vec![0u8; SOLDIER_JOINT_BUF_BYTES as usize];
    Renderer::init_joint_buffer_identity(&mut gpu_buf);

    let pose = [
        Mat4::from_scale_rotation_translation(
            Vec3::new(1.0, 1.0, 1.0),
            Quat::from_rotation_y(std::f32::consts::FRAC_PI_3),
            Vec3::new(0.5, 1.25, -0.75),
        ),
        Mat4::from_scale_rotation_translation(
            Vec3::new(1.0, 1.0, 1.0),
            Quat::from_rotation_x(0.45) * Quat::from_rotation_z(-0.25),
            Vec3::new(-0.3, 0.8, 0.2),
        ),
        Mat4::from_translation(Vec3::new(2.0, -1.0, 3.0)),
    ];
    let cpu_expected = crate::engine::skin::joint_matrix_buffer(&pose);
    let wrote = Renderer::write_soldier_joints_frame(&mut gpu_buf, &[&pose], 0);
    assert_eq!(wrote, 1);

    let read_mat_floats = |buf: &[u8], slot: usize, joint: usize| -> [f32; 16] {
        let base = (slot * MAX_SOLDIER_JOINTS as usize + joint) * SOLDIER_JOINT_MAT_BYTES;
        let mut out = [0.0f32; 16];
        for (k, v) in out.iter_mut().enumerate() {
            let o = base + k * 4;
            *v = f32::from_le_bytes([buf[o], buf[o + 1], buf[o + 2], buf[o + 3]]);
        }
        out
    };

    for j in 0..pose.len() {
        let got = read_mat_floats(&gpu_buf, 0, j);
        for k in 0..16 {
            let want = cpu_expected[j * 16 + k];
            assert!(
                (got[k] - want).abs() < 1e-6,
                "关节 {j} 元素 {k} 不匹配：got={} want={want}",
                got[k]
            );
        }
    }
    // 未用到的尾槽保持单位阵，不是未初始化全零
    assert_eq!(
        read_mat_floats(&gpu_buf, MAX_SOLDIER_INSTANCES as usize - 1, 0),
        Mat4::IDENTITY.to_cols_array()
    );
}

/// 🔴 GPU 骨骼变换第 2 步：连续两帧切换 2 个不同姿势，第 1 帧数据绝对不许在第 2 帧残留。
///
/// 反向验证：把 `write_soldier_joint_slot` 里 `for j in active..joints_cap {` 改成 `for j in active..active {` ⇒ 第 2 帧第 3 个关节残留第 1 帧数据，断言红。
#[test]
fn soldier_joint_buffer_leaves_no_stale_pose_across_consecutive_frames() {
    use glam::{Mat4, Quat, Vec3};

    let mut gpu_buf = vec![0u8; SOLDIER_JOINT_BUF_BYTES as usize];
    Renderer::init_joint_buffer_identity(&mut gpu_buf);

    let pose_a_0: Vec<Mat4> = (0..6)
        .map(|j| {
            Mat4::from_rotation_translation(
                Quat::from_rotation_y(0.3 * (j as f32 + 1.0)),
                Vec3::new(1.0 + j as f32, 2.0, -3.0),
            )
        })
        .collect();
    let pose_a_1: Vec<Mat4> = (0..4)
        .map(|j| Mat4::from_translation(Vec3::new(-2.0, j as f32 + 0.5, 4.0)))
        .collect();

    // 第 1 帧：2 名士兵，分别 6 个 / 4 个非单位关节
    let prev = Renderer::write_soldier_joints_frame(&mut gpu_buf, &[&pose_a_0, &pose_a_1], 0);
    assert_eq!(prev, 2);

    // 第 2 帧：换第 2 个姿势（只剩 1 名士兵，且仅 2 个关节）
    let pose_b = [
        Mat4::from_rotation_translation(
            Quat::from_rotation_z(-0.7),
            Vec3::new(-5.0, 1.5, 0.25),
        ),
        Mat4::from_translation(Vec3::new(0.75, -0.5, 6.0)),
    ];
    let active = Renderer::write_soldier_joints_frame(&mut gpu_buf, &[&pose_b], prev);
    assert_eq!(active, 1);

    let read_mat = |buf: &[u8], slot: usize, joint: usize| -> [f32; 16] {
        let base = (slot * MAX_SOLDIER_JOINTS as usize + joint) * SOLDIER_JOINT_MAT_BYTES;
        let mut out = [0.0f32; 16];
        for (k, v) in out.iter_mut().enumerate() {
            let o = base + k * 4;
            *v = f32::from_le_bytes([buf[o], buf[o + 1], buf[o + 2], buf[o + 3]]);
        }
        out
    };
    let id_arr = Mat4::IDENTITY.to_cols_array();

    // 新姿势的 0..2 关节准确写入姿势 B
    let want_b = crate::engine::skin::joint_matrix_buffer(&pose_b);
    for j in 0..2 {
        let got = read_mat(&gpu_buf, 0, j);
        for k in 0..16 {
            assert!((got[k] - want_b[j * 16 + k]).abs() < 1e-6);
        }
    }
    // 原姿势 A 的 2..6 尾部关节必须清回单位阵，绝不残留第 1 帧矩阵
    for j in 2..6 {
        assert_eq!(
            read_mat(&gpu_buf, 0, j),
            id_arr,
            "士兵 0 关节 {j} 残留了第 1 帧姿势 A 数据"
        );
    }
    // 原第 2 名士兵（槽 1）的关节必须全部清回单位阵
    for j in 0..4 {
        assert_eq!(
            read_mat(&gpu_buf, 1, j),
            id_arr,
            "士兵 1 关节 {j} 残留了第 1 帧数据"
        );
    }
}

/// 🔴 GPU 骨骼变换第 3 步：非单位姿势下，GPU 顶点属性 (`SoldierSkinAttr`) 与
/// 存储缓冲展平格式计算出的顶点位置必须与 CPU `anim::posed_positions` 误差 < 1e-5。
///
/// 反向验证：在 `app_assets.rs` 的 `pose_matrices_at` 里把 `* ib` 改成只乘 `Mat4::IDENTITY` ⇒ 绑定偏移未生效，位置误差远大于 1e-5，断言红。
#[test]
fn soldier_skin_wgsl_matches_cpu_posed_positions_within_1e5() {
    use glam::Vec3;

    let bytes = std::fs::read("tools/fixtures/skinned_bar.glb")
        .expect("读取测试骨骼模型 tools/fixtures/skinned_bar.glb 失败");
    let asset = crate::app_assets::parse_soldier_glb_bytes(&bytes)
        .expect("解析骨骼测试资产失败");
    let sd = asset.skin_data.as_ref().expect("skinned_bar 必须带骨骼数据");
    let t = 1.042f32;
    let pose_mats = sd.pose_matrices_at(t);
    assert!(
        pose_mats.iter().any(|&m| m != glam::Mat4::IDENTITY),
        "非零时刻必须产生非单位骨骼矩阵"
    );

    let (json, _) = crate::engine::skin::split_glb(&bytes).unwrap();
    let worlds = crate::engine::anim::sample_pose_worlds(&json, 0, &sd.channels, t);
    let cpu_posed =
        crate::engine::anim::posed_positions(&sd.skin, &sd.joint_nodes, &sd.base_positions, &worlds);

    let attrs = sd.skin_attrs();
    assert_eq!(attrs.len(), sd.base_positions.len());

    let mut gpu_buf = vec![0u8; SOLDIER_JOINT_BUF_BYTES as usize];
    Renderer::init_joint_buffer_identity(&mut gpu_buf);
    let wrote = Renderer::write_soldier_joints_frame(&mut gpu_buf, &[&pose_mats], 0);
    assert_eq!(wrote, 1);

    let slot_bytes = MAX_SOLDIER_JOINTS as usize * SOLDIER_JOINT_MAT_BYTES;
    let read_joint_mat = |joint_idx: u16| -> glam::Mat4 {
        let j = (joint_idx as usize).min(MAX_SOLDIER_JOINTS as usize - 1);
        let off = j * SOLDIER_JOINT_MAT_BYTES;
        let mut c = [0.0f32; 16];
        for k in 0..16 {
            let p = off + k * 4;
            c[k] = f32::from_le_bytes([gpu_buf[p], gpu_buf[p + 1], gpu_buf[p + 2], gpu_buf[p + 3]]);
        }
        glam::Mat4::from_cols_array(&c)
    };

    let mut max_err = 0.0f32;
    let mut max_disp = 0.0f32;
    for (i, (&p, attr)) in sd.base_positions.iter().zip(&attrs).enumerate() {
        let wsum = attr.weights[0] + attr.weights[1] + attr.weights[2] + attr.weights[3];
        let gpu_p = if wsum > 1e-6 {
            let p4 = p.extend(1.0);
            let acc = (read_joint_mat(attr.joints[0]) * p4) * attr.weights[0]
                + (read_joint_mat(attr.joints[1]) * p4) * attr.weights[1]
                + (read_joint_mat(attr.joints[2]) * p4) * attr.weights[2]
                + (read_joint_mat(attr.joints[3]) * p4) * attr.weights[3];
            Vec3::new(acc.x, acc.y, acc.z)
        } else {
            p
        };
        let err = (gpu_p - cpu_posed[i]).length();
        max_err = max_err.max(err);
        max_disp = max_disp.max((gpu_p - p).length());
    }
    assert!(
        max_err < 1e-5,
        "GPU 骨骼顶点变换与 CPU posed_positions 最大误差={max_err} >= 1e-5（slot_bytes={slot_bytes}）"
    );
    assert!(
        max_disp > 0.7,
        "姿势 t={t} 应带动顶点发生明显位移，实际最大位移={max_disp}"
    );
}

/// 🔴 GPU 骨骼变换第 3 步隔离守卫：
/// 1) 仅 `SKIN_VERTEX_SHADER_WGSL` 与 `SKIN_SHADOW_VERTEX_SHADER_WGSL` 读 `@binding(14)`，`VERTEX_SHADER_WGSL` / `SHADOW_VERTEX_SHADER_WGSL` / `MESH_SHADER_WGSL` 保持原样未改；
/// 2) `descriptors.rs` 池 `STORAGE_BUFFER` 计数必须与主集 binding 2+14 + 阴影集 binding 2+14（`max_frames * 4`）一致。
///
/// 反向验证：把 `descriptors.rs` 里 `let storage_desc_count = (max_frames * 4) as u32;` 改回 `max_frames * 3` ⇒ 池计数断言红。
#[test]
fn soldier_skin_pipeline_isolates_descriptor_pool_and_existing_shaders() {
    let build = std::fs::read_to_string("build.rs").expect("读 build.rs 失败");
    fn body<'a>(src: &'a str, marker: &str) -> &'a str {
        let s = src.find(marker).expect("找不到着色器常量");
        let r = &src[s + marker.len()..];
        let e = r.find("\"#;").expect("着色器常量未闭合");
        &r[..e]
    }
    let skin_wgsl = body(&build, "const SKIN_VERTEX_SHADER_WGSL: &str = r#\"");
    let std_wgsl = body(&build, "const VERTEX_SHADER_WGSL: &str = r#\"");
    let mesh_wgsl = body(&build, "const MESH_SHADER_WGSL: &str = r#\"");
    let shadow_std_wgsl = body(&build, "const SHADOW_VERTEX_SHADER_WGSL: &str = r#\"");

    assert!(
        skin_wgsl.contains("@binding(14)")
            && skin_wgsl.contains("SOLDIER_SKIN_BASE: u32 = 83011u")
            && skin_wgsl.contains("MAX_SOLDIER_JOINTS: u32 = 64u"),
        "SKIN_VERTEX_SHADER_WGSL 缺少 @binding(14) 或槽位常量同步"
    );
    assert_eq!(SOLDIER_INSTANCE_BASE, 83011);
    assert_eq!(MAX_SOLDIER_JOINTS, 64);
    assert!(
        !std_wgsl.contains("joint_mats") && !std_wgsl.contains("@binding(14)"),
        "VERTEX_SHADER_WGSL 不许被骨骼读取污染"
    );
    assert!(
        !mesh_wgsl.contains("joint_mats") && !mesh_wgsl.contains("@binding(14)"),
        "MESH_SHADER_WGSL 不许被骨骼读取污染"
    );
    assert!(
        !shadow_std_wgsl.contains("joint_mats") && !shadow_std_wgsl.contains("@binding(14)"),
        "SHADOW_VERTEX_SHADER_WGSL 不许被骨骼读取污染"
    );

    let desc = include_str!("descriptors.rs");
    assert!(
        desc.contains(".binding(SOLDIER_JOINT_BINDING)")
            && desc.contains("let storage_desc_count = (max_frames * 4) as u32;"),
        "descriptors.rs 必须同步声明 binding 14 与 max_frames * 4 个 STORAGE_BUFFER"
    );
}

/// 🔴 任务 3：在 `time=0.0` 与 `time=0.5` 两个采样下，GPU 关节矩阵缓冲写入结果与 CPU 期望值误差 `< 1e-6`。
#[test]
fn soldier_joint_buffer_matches_cpu_anim_at_t0_and_t05() {
    let bytes = std::fs::read("tools/fixtures/skinned_bar.glb")
        .expect("读取 tools/fixtures/skinned_bar.glb 失败");
    let asset = crate::app_assets::parse_soldier_glb_bytes(&bytes)
        .expect("解析骨骼测试资产失败");
    let sd = asset.skin_data.as_ref().expect("skinned_bar 必须带骨骼");
    let clip_name = sd.default_clip_name();
    assert_eq!(clip_name, "rigAction");

    let mut worst_err = 0.0f32;
    let mut gpu_samples = Vec::new();
    for t in [0.0f32, 0.5f32] {
        let gpu_mats = sd.pose_matrices_for(clip_name, t);
        let (chs, _) = sd.clip_channels(clip_name);
        let cpu_worlds = crate::engine::anim::sample_pose_worlds_cached(
            &sd.node_parents,
            &sd.base_locals,
            chs,
            t,
        );
        let mut gpu_buf = vec![0u8; SOLDIER_JOINT_BUF_BYTES as usize];
        Renderer::init_joint_buffer_identity(&mut gpu_buf);
        let wrote = Renderer::write_soldier_joints_frame(&mut gpu_buf, &[&gpu_mats], 0);
        assert_eq!(wrote, 1);

        let mut uploaded_j1 = [0.0f32; 16];
        for (k, &node) in sd.joint_nodes.iter().enumerate() {
            let expected = cpu_worlds[node] * sd.skin.inverse_bind[k];
            let expected_arr = expected.to_cols_array();
            let off = k * SOLDIER_JOINT_MAT_BYTES;
            for c in 0..16 {
                let p = off + c * 4;
                let got = f32::from_le_bytes([
                    gpu_buf[p],
                    gpu_buf[p + 1],
                    gpu_buf[p + 2],
                    gpu_buf[p + 3],
                ]);
                worst_err = worst_err.max((got - expected_arr[c]).abs());
                if k == 1 {
                    uploaded_j1[c] = got;
                }
            }
        }
        gpu_samples.push(uploaded_j1);
    }
    assert!(
        worst_err < 1e-6,
        "t=0 与 t=0.5 关节缓冲与 CPU 期望最大误差={worst_err} >= 1e-6"
    );
    let diff_0_05: f32 = gpu_samples[0]
        .iter()
        .zip(&gpu_samples[1])
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f32::max);
    assert!(diff_0_05 > 0.1, "t=0 与 t=0.5 关节矩阵应明显不同，实际 {diff_0_05}");
}

/// 🔴 第 8 批任务 1（顶点精度 + 投影联动）：`SKIN_SHADOW_VERTEX_SHADER_WGSL` 与主 pass
/// `SKIN_VERTEX_SHADER_WGSL` 使用完全相同的绑定槽、顶点属性输入与混合矩阵公式，在姿势 `t=0.0`、
/// `t=0.5`、`t=1.042` 下两通道世界位置差 `< 1e-5`，且投影 UV 随骨骼摆动明显位移。
#[test]
fn shadow_skin_vertex_shader_matches_main_skin_positions_across_poses() {
    let build = std::fs::read_to_string("build.rs").expect("读 build.rs 失败");
    fn body<'a>(src: &'a str, marker: &str) -> &'a str {
        let s = src.find(marker).expect("找不到着色器常量");
        let r = &src[s + marker.len()..];
        let e = r.find("\"#;").expect("着色器常量未闭合");
        &r[..e]
    }
    let main_wgsl = body(&build, "const SKIN_VERTEX_SHADER_WGSL: &str = r#\"");
    let shadow_wgsl = body(&build, "const SKIN_SHADOW_VERTEX_SHADER_WGSL: &str = r#\"");

    fn collect_spirv_bindings(words: &[u32]) -> (Vec<u32>, Vec<u32>) {
        assert!(
            words.len() >= 5 && words[0] == 0x0723_0203,
            "SPIR-V 魔数非法"
        );
        let mut bindings = Vec::new();
        let mut locations = Vec::new();
        let mut i = 5usize;
        while i < words.len() {
            let wc = (words[i] >> 16) as usize;
            let op = words[i] & 0xFFFF;
            assert!(wc >= 1 && i + wc <= words.len(), "SPIR-V 指令越界");
            if op == 71 && wc >= 4 {
                // OpDecorate: [hdr, target_id, decoration, value...]
                match words[i + 2] {
                    33 => bindings.push(words[i + 3]),  // Decoration::Binding
                    30 => locations.push(words[i + 3]), // Decoration::Location
                    _ => {}
                }
            }
            i += wc;
        }
        bindings.sort_unstable();
        bindings.dedup();
        locations.sort_unstable();
        locations.dedup();
        (bindings, locations)
    }

    let (main_binds, _) = collect_spirv_bindings(crate::shaders::SKIN_VS_SPIRV);
    let (shadow_binds, shadow_locs) = collect_spirv_bindings(crate::shaders::SKIN_SHADOW_VS_SPIRV);
    for b in [0, 2, SOLDIER_JOINT_BINDING] {
        assert!(main_binds.contains(&b), "主骨骼 SPIR-V 缺绑定 {b}: {main_binds:?}");
        assert!(shadow_binds.contains(&b), "阴影骨骼 SPIR-V 缺绑定 {b}: {shadow_binds:?}");
    }
    assert_eq!(
        shadow_locs,
        vec![0, 4, 5],
        "阴影骨骼 SPIR-V 顶点属性 location 必须匹配 Vertex + SoldierSkinAttr"
    );
    assert!(
        main_wgsl.contains("SOLDIER_SKIN_BASE: u32 = 83011u")
            && shadow_wgsl.contains("SOLDIER_SKIN_BASE: u32 = 83011u")
            && shadow_wgsl.contains("MAX_SOLDIER_JOINTS: u32 = 64u")
            && shadow_wgsl.contains("shadow_vp.view_proj * inst.model * vec4<f32>(skinned_pos, 1.0)"),
        "阴影骨骼 WGSL 公式或常量不同步"
    );

    let bytes = std::fs::read("tools/fixtures/skinned_bar.glb").expect("读取 skinned_bar.glb 失败");
    let asset = crate::app_assets::parse_soldier_glb_bytes(&bytes).expect("解析资产失败");
    let sd = asset.skin_data.as_ref().expect("必须带骨骼");
    let clip = sd.default_clip_name();
    let attrs = sd.skin_attrs();
    let light_vp = crate::engine::lighting::shadow_view_proj(
        glam::Vec3::new(0.6, 0.7, 0.35).normalize(),
        glam::Vec3::ZERO,
        80.0,
        1.0,
        160.0,
    );

    let mut uv_v2 = Vec::new();
    for t in [0.0f32, 0.5f32, 1.042f32] {
        let mats = sd.pose_matrices_for(clip, t);
        let cpu_verts = sd.posed_vertices_at_clip(&asset.verts, &asset.indices, clip, t);
        let mut worst_err = 0.0f32;
        for (i, attr) in attrs.iter().enumerate() {
            let gpu_pos = crate::engine::skin::shader_reference_skin(
                sd.base_positions[i],
                attr.joints,
                attr.weights,
                &mats,
            );
            let cpu_pos = glam::Vec3::new(cpu_verts[i][0], cpu_verts[i][1], cpu_verts[i][2]);
            worst_err = worst_err.max((gpu_pos - cpu_pos).length());
            if i == 2 {
                let p = light_vp * glam::Vec4::new(gpu_pos.x, gpu_pos.y, gpu_pos.z, 1.0);
                uv_v2.push(glam::Vec2::new(p.x * 0.5 + 0.5, 1.0 - (p.y * 0.5 + 0.5)));
            }
        }
        assert!(
            worst_err < 1e-5,
            "t={t} 主骨骼与阴影骨骼顶点位置误差={worst_err} >= 1e-5"
        );
    }
    let uv_shift_ab = (uv_v2[1] - uv_v2[0]).length();
    let uv_shift_bc = (uv_v2[2] - uv_v2[1]).length();
    assert!(
        uv_shift_ab > 1e-3 && uv_shift_bc > 1e-3,
        "骨骼动作必须带动阴影图投影 UV 位移：A->B={uv_shift_ab}, B->C={uv_shift_bc}"
    );
}

/// 🔴 第 8 批任务 1（阴影 pass 骨骼开关守卫）：`shadow.rs` 必须把 `@binding(14)` 接入阴影描述符集、
/// 创建 `shadow_skin_pipeline` 并在 `record_shadow_pass` 里用它画骨骼士兵（画完立即切回 `shadow_pipeline`）。
///
/// 反向验证：在 `shadow.rs` 的 `record_shadow_pass` 中把 `let use_skin = self.gpu_skin_enabled` 改成
/// `let use_skin = false && self.gpu_skin_enabled` ⇒ 阴影仍读未变形缓冲，本判据红。
#[test]
fn shadow_pass_binds_skinned_pipeline_and_joint_buffer_for_soldiers() {
    let prod = include_str!("shadow.rs").split("#[cfg(test)]").next().unwrap_or("");
    let code: String = prod
        .lines()
        .filter(|l| {
            let t = l.trim_start();
            !(t.starts_with("//") || t.starts_with("*") || t.starts_with("/*"))
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        code.contains("binding(SOLDIER_JOINT_BINDING)")
            && code.contains("self.soldier_joint_buffers[i]"),
        "shadow_descriptor_set_layout 必须绑定士兵骨骼 SSBO"
    );
    let rec_start = code.find("fn record_shadow_pass").expect("缺少 record_shadow_pass");
    let rec = &code[rec_start..];
    let use_pos = rec
        .find("let use_skin = self.gpu_skin_enabled")
        .expect("record_shadow_pass 缺少 use_skin 门控（仍读未变形缓冲）");
    let after_use = &rec[use_pos..];
    let bind_skin_pos = after_use
        .find("self.shadow_skin_pipeline")
        .expect("use_skin 分支必须绑定 shadow_skin_pipeline");
    let skin_vb_pos = after_use[bind_skin_pos..]
        .find("self.soldier_skin_buffer")
        .expect("绑定 shadow_skin_pipeline 后必须绑定 soldier_skin_buffer");
    let restore_pos = after_use[bind_skin_pos + skin_vb_pos..]
        .find("self.shadow_pipeline")
        .expect("画完骨骼士兵必须切回 shadow_pipeline");
    let _ = restore_pos;
}

/// 🔴 第 9 批任务 1（图集采样门控与 SPIR-V 契约）：
/// 顶点着色器通过 `@location(5) @interpolate(flat) flat_flag` 把 `PROP_ATLAS_INSTANCE_BASE`（83779）起的槽位号
/// 编码进 Authored 子区间 `(1.26..1.3875)`；片元着色器只在 `authored`（`flat_flag in 1.1..1.4`）且
/// `input.flat_flag > 1.255` 时读 `@binding(2) instances` 槽位并按 `textureSampleGrad(prop_atlas_tex, ...)` 采样；
/// `marker` / `ground` / `NPC` 进不了该分支，且 `FS_SPIRV` 中 `@binding(2)` 与 `OpImageSampleExplicitLod` 未被裁剪。
///
/// 反向验证：在 `build.rs` 把 `if (authored && input.flat_flag > 1.255)` 改成
/// `if (false && authored && input.flat_flag > 1.255)` ⇒ 本判据红。
#[test]
fn atlas_cell_fragment_shader_samples_prop_atlas_only_for_authored() {
    let build = std::fs::read_to_string("build.rs").expect("读 build.rs 失败");
    let extract_wgsl = |marker: &str| -> String {
        let s = build.find(marker).expect("找不到着色器常量");
        let r = &build[s + marker.len()..];
        let e = r.find("\"#;").expect("着色器常量未闭合");
        r[..e].to_string()
    };
    let vs_wgsl = extract_wgsl("const VERTEX_SHADER_WGSL: &str = r#\"");
    let skin_vs_wgsl = extract_wgsl("const SKIN_VERTEX_SHADER_WGSL: &str = r#\"");
    let mesh_wgsl = extract_wgsl("const MESH_SHADER_WGSL: &str = r#\"");
    let fs_wgsl = extract_wgsl("const FRAGMENT_SHADER_WGSL: &str = r#\"");

    for (name, src) in [
        ("VERTEX_SHADER_WGSL", &vs_wgsl),
        ("SKIN_VERTEX_SHADER_WGSL", &skin_vs_wgsl),
        ("MESH_SHADER_WGSL", &mesh_wgsl),
        ("FRAGMENT_SHADER_WGSL", &fs_wgsl),
    ] {
        assert!(
            src.contains("@location(5) @interpolate(flat) flat_flag: f32,"),
            "{name} 缺少 @location(5) @interpolate(flat) flat_flag 接口声明"
        );
    }
    assert!(
        vs_wgsl.contains("const PROP_ATLAS_INSTANCE_BASE: u32 = 83779u;")
            && fs_wgsl.contains("const PROP_ATLAS_INSTANCE_BASE: u32 = 83779u;"),
        "VERTEX/FRAGMENT WGSL 缺少 PROP_ATLAS_INSTANCE_BASE = 83779u"
    );
    assert_eq!(PROP_ATLAS_SLOT_BASE, 83_779);
    assert_eq!(INSTANCE_BUFFER_ELEMS, 84_035);

    let desc = include_str!("descriptors.rs");
    assert!(
        desc.contains("vk::ShaderStageFlags::FRAGMENT")
            && fs_wgsl.contains("@group(0) @binding(2) var<storage, read> instances: array<Instance>;"),
        "binding(2) 实例存储缓冲必须开放给 FRAGMENT 阶段并在片元 WGSL 声明"
    );

    assert!(
        fs_wgsl.contains("let authored = input.flat_flag > 1.1 && input.flat_flag < 1.4;")
            && fs_wgsl.contains("if (authored && input.flat_flag > 1.255)")
            && fs_wgsl.contains("textureSampleGrad(prop_atlas_tex, texture_sampler, cell_uv, ddx, ddy)"),
        "FRAGMENT_SHADER_WGSL 缺少只对 Authored 生效的图集槽位采样门控"
    );

    // 校验已编译 FS_SPIRV 确实保留 @binding(2) 存储缓冲装饰与 OpImageSampleExplicitLod（opcode 88）
    let words = crate::shaders::FS_SPIRV;
    assert!(words.len() >= 5 && words[0] == 0x0723_0203);
    let mut has_bind2 = false;
    let mut explicit_lod_ops = 0usize;
    let mut i = 5usize;
    while i < words.len() {
        let wc = (words[i] >> 16) as usize;
        let op = words[i] & 0xFFFF;
        assert!(wc >= 1 && i + wc <= words.len());
        if op == 71 && wc >= 4 && words[i + 2] == 33 && words[i + 3] == 2 {
            has_bind2 = true;
        }
        if op == 88 {
            explicit_lod_ops += 1;
        }
        i += wc;
    }
    assert!(has_bind2, "FS_SPIRV 缺少 @binding(2) 装饰（可能被死代码裁掉）");
    assert!(
        explicit_lod_ops >= 1,
        "FS_SPIRV 缺少 OpImageSampleExplicitLod（textureSampleGrad 可能被死代码裁掉，count={explicit_lod_ops}）"
    );
}

/// 本仓的工具脚本是 Python 写的：Unix 上标准名是 `python3`，而 Windows 的官方安装器只提供
/// `python`（没有 `python3` 这个别名）⇒ 按平台取名；改这里时两个平台的判据都要能跑。
fn python_program() -> &'static str {
    if cfg!(windows) {
        "python"
    } else {
        "python3"
    }
}

/// 🔴 第 10 批任务 1（`inject_check.py` 构建产物闭环自检）：
/// 注入改写 `build.rs` / `assets/rt/*.glsl` 并在恢复后触发重编，校验所有 `assets/*.spv` 与
/// `assets/rt/*.spv` 的 SHA-256；若恢复路径未重编导致产物失配，必须点名文件并退出 2。
///
/// 反向验证：在 `tools/inject_check.py` 把 `return 2  # spv_sha256_mismatch`
/// 改成 `return 0  # spv_sha256_mismatch` ⇒ `.spv` 哈希失配时不再退出 2，本判据红。
#[test]
fn inject_check_rebuilds_and_fails_with_exit_2_on_spv_mismatch() {
    let out = std::process::Command::new(python_program())
        .args(["tools/inject_check.py", "--self-test"])
        .output()
        .expect("执行 python tools/inject_check.py --self-test 失败");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "inject_check --self-test 失败（rc={:?}）：\nstdout:\n{stdout}\nstderr:\n{stderr}",
        out.status.code()
    );
    assert!(
        stdout.contains("INJECT_CHECK SELF_TEST: OK"),
        "缺少自检成功标记：\n{stdout}"
    );
}

/// 🔴 第 11 批任务 0（`.spv` 期望哈希清单与 0/1/2 三态守卫）：
/// 匹配返回 0、单字节修改返回 1 并点名文件与期望/实际值、缺失清单返回 2；且已接入 `judge_audit.py`。
///
/// 反向验证：在 `tools/judge_audit.py` 把 `if spv_rc == 1:  # spv_gate_check`
/// 改成 `if False:` ⇒ 经 `judge_audit.py` 检查 `.spv` 漂移时不再返回 1，本判据红。
#[test]
fn spv_check_detects_manifest_drift_and_missing_manifest_as_distinct_states() {
    let out = std::process::Command::new(python_program())
        .args(["tools/spv_check.py", "--self-test"])
        .output()
        .expect("执行 python3 tools/spv_check.py --self-test 失败");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "spv_check --self-test 失败（rc={:?}）：\nstdout:\n{stdout}\nstderr:\n{stderr}",
        out.status.code()
    );
    assert!(
        stdout.contains("SPV CHECK SELF_TEST: OK"),
        "缺少自检成功标记：\n{stdout}"
    );

    // 端到端通过 judge_audit.py（JUDGE_AUDIT_ROOT 指向隔离临时仓）验证 0 / 1 / 2 三态结局
    let tmp = std::env::temp_dir().join(format!("sf_spv_gate_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(tmp.join("src")).unwrap();
    std::fs::create_dir_all(tmp.join("assets").join("rt")).unwrap();
    std::fs::create_dir_all(tmp.join("tools")).unwrap();
    std::fs::write(
        tmp.join("src").join("dummy.rs"),
        "#[test]\nfn ok_test() {\n    assert_eq!(1, 1);\n}\n",
    )
    .unwrap();
    for entry in std::fs::read_dir("assets").unwrap() {
        let p = entry.unwrap().path();
        if p.extension().and_then(|e| e.to_str()) == Some("spv") {
            std::fs::copy(&p, tmp.join("assets").join(p.file_name().unwrap())).unwrap();
        }
    }
    if let Ok(rt_dir) = std::fs::read_dir("assets/rt") {
        for entry in rt_dir {
            let p = entry.unwrap().path();
            if p.extension().and_then(|e| e.to_str()) == Some("spv") {
                std::fs::copy(&p, tmp.join("assets/rt").join(p.file_name().unwrap())).unwrap();
            }
        }
    }
    std::fs::copy("tools/spv_manifest.txt", tmp.join("tools/spv_manifest.txt")).unwrap();

    let run_judge = || {
        std::process::Command::new(python_program())
            .arg("tools/judge_audit.py")
            .env("JUDGE_AUDIT_ROOT", &tmp)
            .output()
            .expect("运行 judge_audit.py 失败")
    };

    let o0 = run_judge();
    assert_eq!(
        o0.status.code(),
        Some(0),
        "一致清单下 judge_audit 应返回 0：\n{}",
        String::from_utf8_lossy(&o0.stdout)
    );

    let frag = tmp.join("assets/triangle.frag.spv");
    let mut raw = std::fs::read(&frag).unwrap();
    let last = raw.last_mut().unwrap();
    *last ^= 0xFF;
    std::fs::write(&frag, &raw).unwrap();
    let o1 = run_judge();
    let out1 = String::from_utf8_lossy(&o1.stdout);
    assert_eq!(
        o1.status.code(),
        Some(1),
        "单字节改动后 judge_audit 应返回 1：\n{out1}"
    );
    assert!(
        out1.contains("assets/triangle.frag.spv") && out1.contains("expect=") && out1.contains("actual="),
        "漂移输出应点名文件与期望/实际值：\n{out1}"
    );

    std::fs::remove_file(tmp.join("tools/spv_manifest.txt")).unwrap();
    let o2 = run_judge();
    assert_eq!(
        o2.status.code(),
        Some(2),
        "清单缺失时 judge_audit 应返回 2：\n{}",
        String::from_utf8_lossy(&o2.stdout)
    );
    let _ = std::fs::remove_dir_all(&tmp);
}

/// 🔴 第 13 批任务 0（反向验证：把 `tools/judge_audit.py` 里 `# repo_consistency_gate_rc2`
/// 的 `if rc == 2:` 改为 `if False:` ⇒ 本判据立即红；`repo_consistency.py` 内部另含
/// `--self-test` 对 `# repo_consistency_assets_gate` 验证）：
/// `repo_consistency.py --self-test` 必须在隔离临时仓内验证 0（自洽）/ 1（构建修改 assets 或清单漂移）/
/// 2（缺 cargo 或缺清单）三种退出态，且 `judge_audit --consistency` 面对缺失 `Cargo.toml` 目录返回 2。
#[test]
fn repo_consistency_detects_spv_drift_and_missing_cargo() {
    let out = std::process::Command::new(python_program())
        .args(["tools/repo_consistency.py", "--self-test"])
        .output()
        .expect("运行 repo_consistency.py --self-test 失败");
    assert_eq!(
        out.status.code(),
        Some(0),
        "repo_consistency --self-test 应返回 0：\n{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let tmp = std::env::temp_dir().join(format!("rc_missing_root_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(tmp.join("src")).unwrap();
    std::fs::create_dir_all(tmp.join("assets/rt")).unwrap();
    std::fs::create_dir_all(tmp.join("tools")).unwrap();
    std::fs::write(tmp.join("src/dummy.rs"), "#[test]\nfn ok() { assert_eq!(2, 2); }\n").unwrap();
    for entry in std::fs::read_dir("assets").unwrap() {
        let p = entry.unwrap().path();
        if p.extension().and_then(|e| e.to_str()) == Some("spv") {
            std::fs::copy(&p, tmp.join("assets").join(p.file_name().unwrap())).unwrap();
        }
    }
    if let Ok(rt_dir) = std::fs::read_dir("assets/rt") {
        for entry in rt_dir {
            let p = entry.unwrap().path();
            if p.extension().and_then(|e| e.to_str()) == Some("spv") {
                std::fs::copy(&p, tmp.join("assets/rt").join(p.file_name().unwrap())).unwrap();
            }
        }
    }
    std::fs::copy("tools/spv_manifest.txt", tmp.join("tools/spv_manifest.txt")).unwrap();
    let miss = std::process::Command::new(python_program())
        .arg("tools/repo_consistency.py")
        .env("REPO_CONSISTENCY_ROOT", &tmp)
        .output()
        .expect("运行 repo_consistency.py 失败");
    assert_eq!(
        miss.status.code(),
        Some(2),
        "缺少 Cargo.toml 时 repo_consistency 必须退出 2：\n{}",
        String::from_utf8_lossy(&miss.stdout)
    );
    let judge_miss = std::process::Command::new(python_program())
        .args(["tools/judge_audit.py", "--consistency"])
        .env("JUDGE_AUDIT_ROOT", &tmp)
        .output()
        .expect("运行 judge_audit.py --consistency 失败");
    assert_eq!(
        judge_miss.status.code(),
        Some(2),
        "缺少 Cargo.toml 时 judge_audit --consistency 必须返回 2（不能假通过）：\n{}",
        String::from_utf8_lossy(&judge_miss.stdout)
    );
    let _ = std::fs::remove_dir_all(&tmp);
}

/// 🔴 第 14 批任务 0（`repo_consistency` 判定语义修正：只判“构建后必须干净”，前后差异仅作诊断）：
/// 1) 构造“先漂移 → 恢复源码 → 单次运行自动修回干净”（`before=1, after=0, spv=0`）⇒ 必须一次性返回 0 并输出修复计数；
/// 2) 构造“构建后 `assets/` 仍非空/仍漂移” ⇒ 返回 1 并点名具体 `.spv` 与源码。
///
/// 反向验证：在 `tools/repo_consistency.py` 把 `if after_dirty_paths:  # repo_consistency_after_clean_gate`
/// 改为 `if False:` ⇒ 构建后 `assets/` 仍非空时漏放为 0，本判据立即红。
#[test]
fn repo_consistency_allows_single_run_recovery_and_rejects_dirty_assets_after_build() {
    let out = std::process::Command::new(python_program())
        .args(["tools/repo_consistency.py", "--self-test"])
        .output()
        .expect("运行 repo_consistency.py --self-test 失败");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        out.status.code(),
        Some(0),
        "repo_consistency --self-test 必须验证单次恢复(rc=0)与构建后仍脏(rc=1)：\n{stdout}{stderr}"
    );
    assert!(
        stdout.contains("single-run-repair") && stdout.contains("after-dirty"),
        "self-test 必须显式覆盖单次修复与 after-dirty：{stdout}"
    );
}

/// 🔴 **PT 道具 BLAS 的顶点步长必须是 44B `Vertex`，不是 32。**
///
/// 存在理由（2026-12-15 复核 UR-02）：`pt_assets.rs` / `pt_render.rs` 两处都写死
/// `ptri.vertex_stride = 32`，而 `prop_vertex_buffer` 存的是 44B `Vertex`
/// （pos@0 / color@12 / uv@24 / normal@32）⇒ 道具三角形进 BLAS 时从第 1 个顶点起读错位
/// （盒体几何才是 8×f32 = 32B，别混）。默认大城被 400k 三角上限拦下，小场景或放宽
/// `RV3D_PT_MAX_PROP_TRIS` 就会触发。
///
/// 反向验证：把 `pt_assets.rs` 里的 `ptri.vertex_stride = PT_PROP_VERTEX_STRIDE;` 改回
/// `ptri.vertex_stride = 32;` ⇒ 本判据红。
#[test]
fn pt_prop_vertex_stride_matches_the_44_byte_vertex() {
    assert_eq!(
        PT_PROP_VERTEX_STRIDE as usize,
        std::mem::size_of::<Vertex>(),
        "PT 道具步长必须等于 Vertex 的字节数"
    );
    assert_eq!(PT_PROP_VERTEX_STRIDE, 44u64, "Vertex 是 44B（pos/color/uv/normal）");
    for (name, src) in [
        ("pt_assets.rs", include_str!("pt_assets.rs")),
        ("pt_render.rs", include_str!("pt_render.rs")),
    ] {
        let prod = src.split("#[cfg(test)]").next().unwrap_or(src);
        assert!(
            !prod.contains("ptri.vertex_stride = 32"),
            "{name}: 道具 BLAS 的 vertex_stride 又写死 32 了（应为 PT_PROP_VERTEX_STRIDE = 44）"
        );
        assert!(
            prod.contains("ptri.vertex_stride = PT_PROP_VERTEX_STRIDE"),
            "{name}: 道具 BLAS 必须引用 PT_PROP_VERTEX_STRIDE"
        );
    }
}
/// 🔴 **Drop for Renderer 必须释放 SSAO / 深度 resolve / chunk / 道具 LOD 资源。**
///
/// 存在理由（2026-12-15 复核 UR-05）：dev 版 drop.rs 是手抄的 destroy_swapchain 副本（第三次漏项）——
/// depth_resolve_*、ssao_*、chunk_*、prop_lods 都没进释放清单 ⇒ 默认桌面（SSAO 开 + MSAA4，
/// 支持 depth resolve）每局正常退出都在 vkDestroyDevice 时留下存活子对象
/// （VUID-vkDestroyDevice-device-05137）。ssao_* 的按尺寸部分复用
/// destroy_ssao_swapchain_dependent()，一次性对象（pool/set_layout/pipeline/pipeline_layout/render_pass）单独销毁。
///
/// 反向验证：把 drop.rs 里 let _ = self.destroy_ssao_swapchain_dependent(); 改成注释 ⇒ 本判据红。
#[test]
fn renderer_drop_releases_ssao_depth_resolve_chunk_and_prop_lods() {
    let src = include_str!("drop.rs");
    let prod = src.split("#[cfg(test)]").next().unwrap_or(src);
    let code: String = prod
        .lines()
        .filter(|l| {
            let t = l.trim_start();
            !(t.starts_with("//") || t.starts_with("*") || t.starts_with("/*"))
        })
        .collect::<Vec<_>>()
        .join("\n");
    for field in [
        "depth_resolve_views",
        "depth_resolve_images",
        "depth_resolve_memory",
        "ssao_pool",
        "ssao_set_layout",
        "ssao_pipeline",
        "ssao_pipeline_layout",
        "ssao_render_pass",
        "chunk_vertex_buffer",
        "chunk_vertex_memory",
        "chunk_index_buffer",
        "chunk_index_memory",
        "prop_lods",
    ] {
        assert!(
            mentions_renderer_field(&code, field),
            "renderer/drop.rs 里没有释放 {field} —— vkDestroyDevice 时它仍然存活（VUID-vkDestroyDevice-device-05137）"
        );
    }
    assert!(
        code.contains("destroy_ssao_swapchain_dependent()"),
        "Drop 必须复用 destroy_ssao_swapchain_dependent() 拆卸按尺寸的 SSAO 资源"
    );
    // 前置自检（教训 27）：确认扫描面不是空串
    assert!(
        code.contains("destroy_device") && code.len() > 3000,
        "drop.rs 的扫描面看起来不对（长度 {}）",
        code.len()
    );
}
/// 🔴 **HUD 顶点缓冲必须按在飞帧槽位分开，且写入发生在 render() 等完本槽围栏之后。**
///
/// 存在理由（2026-12-15 复核 UR-03）：set_hud_quads 曾在 render() 等围栏之前直接覆写
/// **单份** hud_mapped，而另一在飞帧的 GPU 可能仍在读它（host 写 / device 读竞争），
/// 注释还误称「按在飞帧槽位分开」。现在：字段是按槽位的 Vec、set_hud_quads 只记录、
/// upload_hud_vertices() 在 wait_for_fences 之后写、三处 HUD 绘制都绑 [current_frame]。
///
/// 反向验证：把 frame.rs 里 self.upload_hud_vertices(); 换成注释 ⇒ 本判据红。
#[test]
fn hud_vertex_buffers_are_per_frame_slot_and_uploaded_after_fence_wait() {
    let renderer_src = include_str!("../renderer.rs");
    assert!(
        renderer_src.contains("hud_vertex_buffers: Vec<vk::Buffer>"),
        "HUD 顶点缓冲必须是按槽位的 Vec，不能退回单份"
    );
    assert!(
        renderer_src.contains("hud_mapped: Vec<*mut std::ffi::c_void>"),
        "HUD 映射指针必须按槽位分开"
    );
    let frame_src = include_str!("frame.rs");
    let frame_prod = frame_src.split("#[cfg(test)]").next().unwrap_or(frame_src);
    let after_wait = frame_prod
        .split("self.stage_wait_fence_us = t0.elapsed().as_micros() as u64;")
        .nth(1)
        .expect("frame.rs 应有 stage_wait_fence_us 赋值（render 等围栏之后）");
    let up_rel = after_wait
        .find("self.upload_hud_vertices();")
        .expect("render() 必须在等围栏之后上传 HUD 顶点（upload_hud_vertices）");
    assert!(
        !after_wait[..up_rel].contains("return Err("),
        "HUD 上传之前不得再有早退（否则这条早退路径会跳过本帧上传）"
    );
    let record_src = include_str!("record.rs");
    let record_prod = record_src.split("#[cfg(test)]").next().unwrap_or(record_src);
    let per_frame = record_prod
        .matches("self.hud_vertex_buffers[self.current_frame]")
        .count();
    assert_eq!(
        per_frame, 3,
        "三处 HUD 绘制都必须绑定当前帧槽位的 HUD 缓冲（实际 {per_frame} 处）"
    );
}
/// 🔴 **morph_heights_dispatch 的安全入口必须硬断言数组等长。**
///
/// 存在理由（2026-12-15 复核 U-05）：SIMD 内核只按 out.len() 决定循环上限，base/coarse
/// 更短时 loadu 越界读（UB）；且本仓 release 明确 debug-assertions=false，
/// debug_assert_eq! 不能当守卫。标量路径也只是碰巧靠索引 panic。
///
/// 反向验证：把 geometry.rs 里 assert_eq!(base.len(), out.len(), ...) 改成 debug_assert_eq!
/// ⇒ release 下断言被剔除、本判据红（不 panic）。
///
/// 用 `catch_unwind` + `assert!` 而不是 `#[should_panic]`：后者函数体里没有断言语句，
/// 会被 `judge_audit.py` 判成"声称断言但函数里一条断言都没有"；同时还能校验 panic 消息里的原因。
#[test]
fn morph_heights_dispatch_rejects_mismatched_lengths() {
    let mut out = [0.0f32; 16];
    let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        Renderer::morph_heights_dispatch(&[0.0; 8], &[0.0; 8], 0.5, &mut out);
    }))
    .expect_err("数组不等长必须 panic（安全入口的硬断言；release 下也不许被剔除）");
    let msg = payload
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_default();
    assert!(
        msg.contains("base/out 不等长"),
        "panic 消息应指明 base/out 不等长，实际: {msg}"
    );
}

/// 🔴 **cull_spheres_dispatch 的安全入口必须硬断言四数组等长。**（2026-12-15 复核 U-06）
///
/// 反向验证：把 instances.rs 里 assert_eq!(cy.len(), cx.len(), ...) 改成 debug_assert_eq!
/// ⇒ release 下断言被剔除、本判据红（不 panic）。
#[test]
fn cull_spheres_dispatch_rejects_mismatched_lengths() {
    let planes = [[0.0f32; 4]; 6];
    let mut out = Vec::new();
    let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        Renderer::cull_spheres_dispatch(
            &[0.0; 8],
            &[0.0; 4],
            &[0.0; 8],
            &[1.0; 8],
            &planes,
            &mut out,
        );
    }))
    .expect_err("四数组不等长必须 panic（安全入口的硬断言；release 下也不许被剔除）");
    let msg = payload
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_default();
    assert!(
        msg.contains("cy/cx 不等长"),
        "panic 消息应指明 cy/cx 不等长，实际: {msg}"
    );
}

/// 🔴 **强制 RV3D_FORCE_SIMD=avx512 必须同样受 avx512_enabled() 策略约束。**
///
/// 存在理由（2026-12-15 复核 U-07）：三处分派原先只查 is_x86_feature_detected!("avx512f")，
/// RV3D_DISABLE_AVX512=1 + RV3D_FORCE_SIMD=avx512 仍跑 AVX-512 ⇒ 安全开关与文档同时失效。
///
/// 反向验证：把 simd.rs 里那行改回 is_x86_feature_detected!("avx512f") ⇒ 本判据红。
#[test]
fn forced_avx512_respects_the_avx512_policy() {
    let mut checked = 0;
    for (name, src) in [
        ("simd.rs", include_str!("../simd.rs")),
        ("geometry.rs", include_str!("geometry.rs")),
        ("instances.rs", include_str!("instances.rs")),
    ] {
        let prod = src.split("#[cfg(test)]").next().unwrap_or(src);
        assert!(
            !prod.contains("\"avx512\" => std::is_x86_feature_detected!(\"avx512f\")"),
            "{name}: 强制 avx512 仍只查硬件特性，绕过了 avx512_enabled() 策略"
        );
        assert!(
            prod.contains("\"avx512\" => crate::engine::cpu::avx512_enabled()"),
            "{name}: 强制 avx512 必须走 cpu::avx512_enabled()"
        );
        checked += 1;
    }
    assert_eq!(checked, 3, "应检查三处强制选路（shockwave / morph / cull）");
}
/// 🔴 **纹理像素长度必须严格等于 w*h*4（2026-12-15 复核 UR-13）。**
///
/// 修复前 create_sampled_image / init_texture 用 pixels.len() 直接 copy_nonoverlapping 进
/// w*h*4 的映射窗口，长度失配即越界写（Rust 侧 UB，Vulkan 不报 VUID）。当前调用点恰好等长。
///
/// 反向验证：把 texture_pixel_len_ok 里的 * 4 改成 * 3 ⇒ 本判据红。
#[test]
fn texture_pixel_length_guard_rejects_mismatched_buffers() {
    assert!(super::textures::texture_pixel_len_ok(2, 2, 16));
    assert!(super::textures::texture_pixel_len_ok(640, 400, 640 * 400 * 4));
    assert!(!super::textures::texture_pixel_len_ok(2, 2, 15), "少 1 字节必须拒绝");
    assert!(
        !super::textures::texture_pixel_len_ok(2, 2, 17),
        "多 1 字节必须拒绝（会越界写映射内存）"
    );
    let src = include_str!("textures.rs");
    let prod = src.split("#[cfg(test)]").next().unwrap_or(src);
    let calls = prod.matches("!texture_pixel_len_ok(").count();
    assert!(
        calls >= 2,
        "create_sampled_image 与 init_texture 两个入口都必须校验（实际 {calls} 处）"
    );
}
/// 🔴 **地形 LOD 顶点缓冲必须按在飞帧槽位分开，morph 只写当前槽位。**
///
/// 存在理由（2026-12-15 复核 UR-08）：update_terrain_lod_morph 在 render() 里只等当前槽围栏
/// 就写顶点缓冲；单份缓冲会被另一在飞帧的 GPU 地形绘制同时读（host 写 / device 读竞争，
/// 过渡带裂缝/撕裂）。现在每槽一份、morph 写 [current_frame]、主/阴影两处绘制都绑 [current_frame]。
///
/// 反向验证：把 record.rs 里 mesh.vertex_buffers[self.current_frame] 改成 [0] ⇒ 本判据红。
#[test]
fn terrain_lod_vertex_buffers_are_per_frame_slot() {
    let renderer_src = include_str!("../renderer.rs");
    assert!(
        renderer_src.contains("vertex_buffers: Vec<vk::Buffer>"),
        "TerrainLodMesh 的顶点缓冲必须是按槽位的 Vec，不能退回单份"
    );
    let record = include_str!("record.rs");
    assert!(
        record.contains("[mesh.vertex_buffers[self.current_frame]]"),
        "主 pass 地形绘制必须绑定当前帧槽位的顶点缓冲"
    );
    let shadow = include_str!("shadow.rs");
    assert!(
        shadow.contains("[mesh.vertex_buffers[self.current_frame]]"),
        "阴影 pass 地形绘制必须绑定当前帧槽位的顶点缓冲"
    );
    let geo = include_str!("geometry.rs");
    assert!(
        geo.contains("mesh.vertex_mapped.get(cur)"),
        "morph 必须只写当前帧槽位的映射顶点缓冲"
    );
    let drop_src = include_str!("drop.rs");
    assert!(
        drop_src.contains("mesh.vertex_buffers") && drop_src.contains("mesh.vertex_buffers_memory"),
        "Drop 必须释放所有槽位的地形顶点缓冲"
    );
}

/// UR-16（第 35 批）：marker 区最后一格留给 chunk —— marker 只能写 `MAX_MARKER_SLOTS` 项。
/// 1) 槽位等式：`MARKER_SLOT_BASE + MAX_MARKER_SLOTS == CHUNK_INSTANCE_INDEX`，chunk 槽后紧接 NPC 区；
/// 2) instances.rs 容量截断全用 `MAX_MARKER_SLOTS`（不再有 `MAX_MARKER_INSTANCES as usize`）；
/// 3) upload_markers 有 debug_assert 与 marker_count 截断 + 循环 `.take(marker_count)`；
/// 4) 纯函数 `world_markers_unchanged` 对「输入满 8192 项、静态前缀 8191」按截断口径比较。
///
/// 反向验证：把 `gpu_layout.rs` 里 `pub(crate) const MAX_MARKER_SLOTS: u32 = MAX_MARKER_INSTANCES - 1;`
/// 改成 `= MAX_MARKER_INSTANCES;` ⇒ 槽位等式断言红。
#[cfg(test)]
mod chunk_slot_marker_tests {
    use super::*;

    /// 🔴 UR-16（第 35 批）：marker 区最后一格留给 chunk —— 槽位等式、instances 截断口径、
    /// upload 兜底截断、`world_markers_unchanged` 的满输入截断比较。
    ///
    /// 反向验证：把 `gpu_layout.rs` 里 `pub(crate) const MAX_MARKER_SLOTS: u32 = MAX_MARKER_INSTANCES - 1;`
    /// 改成 `= MAX_MARKER_INSTANCES;` ⇒ 槽位等式断言红。
    #[test]
    fn marker_slots_leave_last_slot_to_chunk_and_upload_is_capped() {
        assert_eq!(MAX_MARKER_SLOTS, MAX_MARKER_INSTANCES - 1);
        assert_eq!(
            MARKER_SLOT_BASE + MAX_MARKER_SLOTS,
            CHUNK_INSTANCE_INDEX,
            "marker 槽位不得覆盖 CHUNK_INSTANCE_INDEX"
        );
        assert_eq!(
            CHUNK_INSTANCE_INDEX + 1,
            NPC_SLOT_BASE,
            "chunk 槽之后应紧接 NPC 区"
        );
        let code: String = include_str!("instances.rs")
            .lines()
            .filter(|l| {
                let t = l.trim_start();
                !(t.starts_with("//") || t.starts_with('*') || t.starts_with("/*"))
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            !code.contains("MAX_MARKER_INSTANCES as usize"),
            "instances.rs 还有按物理容量的截断（满 8192 会覆盖 chunk 槽）"
        );
        assert!(
            code.contains("min(MAX_MARKER_SLOTS)"),
            "upload_markers 缺 marker_count 截断"
        );
        assert!(
            code.contains("debug_assert!(")
                && code.contains("self.markers.len() <= MAX_MARKER_SLOTS as usize"),
            "upload_markers 缺 markers 长度的 debug_assert"
        );
        assert!(
            code.contains(".take(marker_count as usize)"),
            "marker 写入循环缺 .take(marker_count) 兜底"
        );

        // 纯函数：输入满 MAX_MARKER_INSTANCES 项时，只比前 MAX_MARKER_SLOTS 项（截断口径一致）
        let mk = |x: f32| WorldMarker {
            model: glam::Mat4::from_translation(glam::Vec3::new(x, 0.0, 0.0)),
            tint: [1.0, 1.0, 1.0, 1.0],
        };
        let incoming: Vec<WorldMarker> =
            (0..MAX_MARKER_INSTANCES).map(|i| mk(i as f32)).collect();
        let stored: Vec<InstanceData> = incoming
            .iter()
            .take(MAX_MARKER_SLOTS as usize)
            .map(|m| InstanceData {
                model: m.model.to_cols_array(),
                tint: m.tint,
            })
            .collect();
        assert!(
            Renderer::world_markers_unchanged(&incoming, &stored, MAX_MARKER_SLOTS as usize),
            "满容量输入应按 MAX_MARKER_SLOTS 截断后再比较"
        );
        // 正对照：前 8191 项有差异时必须判"变了"
        let mut stored2 = stored.clone();
        stored2[0].tint[0] = 0.5;
        assert!(!Renderer::world_markers_unchanged(
            &incoming,
            &stored2,
            MAX_MARKER_SLOTS as usize
        ));
    }
}

/// UR-19（第 36 批）：PT 道具缓存键必须带单调 `prop_generation`。
#[cfg(test)]
mod pt_prop_key_tests {
    use super::*;

    /// 🔴 UR-19（第 36 批）：`pt_prop_cache_key` 把 `prop_generation` 编进键 —— 同句柄同索引数、
    /// 只是 generation 不同也必须判「场景变了」（否则不扩容原地覆写 / 驱动复用句柄时 BLAS 用旧几何）。
    ///
    /// 反向验证：把 `pt_render.rs` 里 `let gen_field = if true { // pt_prop_key_generation`
    /// 改成 `if false {` ⇒ 键里 generation 恒 0，两条键相等，本判据红。
    #[test]
    fn pt_prop_cache_key_includes_generation_so_overwritten_geometry_rebuilds() {
        use super::super::pt_render::pt_prop_cache_key;
        let a = pt_prop_cache_key(1, vk::Buffer::null(), vk::Buffer::null(), 1234);
        let b = pt_prop_cache_key(2, vk::Buffer::null(), vk::Buffer::null(), 1234);
        assert_ne!(
            a, b,
            "同句柄同索引数、generation 不同必须键不同（防句柄复用漏重建）"
        );
        assert_eq!(
            a,
            pt_prop_cache_key(1, vk::Buffer::null(), vk::Buffer::null(), 1234),
            "同 generation 必须相等"
        );
        // 结构扫描：set_props 成功路径递增代数；pt_render 用 helper 组键；字段是四元组
        let parts = include_str!("parts.rs");
        assert!(
            parts.contains("prop_generation = self.prop_generation.wrapping_add(1)"),
            "set_props 成功路径未递增 prop_generation"
        );
        let pt = include_str!("pt_render.rs");
        assert!(
            pt.contains("pt_prop_cache_key("),
            "pt_render 未用 pt_prop_cache_key 组键"
        );
        assert!(
            include_str!("../renderer.rs").contains("pt_prop_key: (u64, u64, u64, u32)"),
            "pt_prop_key 字段不是带 generation 的四元组"
        );
    }
}

/// 🧹 第 37 批（UR-12）：PT 初始化 / 构建 / 一次性路径的错误路径资源生命周期。
#[cfg(test)]
mod pt_error_path_guard_tests {
    /// 截取 `start`（含）到其后第一个 `end` 之前的源码。
    fn region<'a>(src: &'a str, start: &str, end: &str) -> &'a str {
        let i = src.find(start).unwrap_or_else(|| panic!("找不到 {start}"));
        let rest = &src[i + 1..];
        let j = rest
            .find(end)
            .unwrap_or_else(|| panic!("找不到结束标记 {end}"))
            + i
            + 1;
        &src[i..j]
    }

    /// 🔴 UR-12（第 37 批）：PT 的初始化 / 构建 / 一次性入口一律用 Drop 守卫兜错误路径。
    ///
    /// 1) `device.rs`：可复用的 `CmdBufferGuard` 分配器（`allocate_guarded_command_buffer`）
    ///    与 `HostBufferGuard`（Drop 先 unmap 再销毁 buffer/memory）；
    /// 2) `pt_assets.rs`：`PtAssetsGuard` / `PtOneShotGuard` 都有 Drop；资产守卫 Drop 调
    ///    `pt_destroy_assets_raw`；
    /// 3) `init_pt_resident` 不再有裸 `free_command_buffers` / 裸 destroy，走两个守卫并
    ///    `g.keep = true` + `assets_guard.take()` 交接；
    /// 4) `build_pt_as` 用 `PtAssetsGuard::new` 逐步登记，末尾 `guard.take()`；
    /// 5) `pt_scene_rebuild` 命令缓冲走守卫、无显式 `free_command_buffers`；
    /// 6) `run_pt_view` / `run_pt_bench` 两个调试入口都持有两个守卫 + 命令缓冲守卫 +
    ///    `HostBufferGuard`，函数体里不再有显式 destroy / pt_destroy_assets。
    ///
    /// 反向验证：把 `pt_assets.rs` 里 `PtAssetsGuard` Drop 的
    /// `pt_destroy_assets_raw(self.instance, self.device, &self.assets);` 改成
    /// `let _ = &self.assets;` ⇒ 守卫不再清理资产，本判据红。
    #[test]
    fn pt_init_and_one_shot_paths_are_drop_guarded() {
        let dev = include_str!("device.rs");
        for needle in [
            "pub(crate) struct CmdBufferGuard",
            "pub(crate) fn allocate_guarded_command_buffer",
            "pub(crate) struct HostBufferGuard",
            "impl Drop for HostBufferGuard",
        ] {
            assert!(dev.contains(needle), "device.rs 缺少 `{needle}`");
        }

        let pa = include_str!("pt_assets.rs");
        for needle in [
            "impl Drop for PtAssetsGuard",
            "impl Drop for PtOneShotGuard",
            "pt_destroy_assets_raw(self.instance, self.device, &self.assets)",
        ] {
            assert!(pa.contains(needle), "pt_assets.rs 缺少 `{needle}`");
        }

        let init = region(pa, "fn init_pt_resident(", "fn destroy_pt_resident(");
        for needle in [
            "PtAssetsGuard::from_assets",
            "PtOneShotGuard::new",
            "allocate_guarded_command_buffer",
            "g.keep = true",
            "assets_guard.take()",
        ] {
            assert!(init.contains(needle), "init_pt_resident 缺少 `{needle}`");
        }
        for banned in [
            "free_command_buffers",
            "destroy_shader_module",
            "destroy_pipeline(",
            "destroy_descriptor_pool(",
            "destroy_image_view",
        ] {
            assert!(
                !init.contains(banned),
                "init_pt_resident 里还有显式 `{banned}` —— 与守卫叠加会二次销毁"
            );
        }

        let build = region(pa, "fn build_pt_as(", "fn pt_fill_geom(");
        for needle in [
            "PtAssetsGuard::new",
            "guard.assets.verts_buf = vbuf",
            "guard.assets.idx_buf = ibuf",
            "guard.assets.mat_buf = mbuf",
            "guard.take()",
        ] {
            assert!(build.contains(needle), "build_pt_as 缺少 `{needle}`");
        }
        assert!(
            !build.contains("Ok(assets)"),
            "build_pt_as 又直接返回裸 assets（守卫的 take() 被绕过）"
        );

        let rebuild = region(pa, "fn pt_scene_rebuild(", "fn pt_refresh_dset(");
        assert!(
            rebuild.contains("allocate_guarded_command_buffer"),
            "pt_scene_rebuild 的命令缓冲没走守卫"
        );
        assert!(
            !rebuild.contains("free_command_buffers"),
            "pt_scene_rebuild 里还有显式 free_command_buffers"
        );

        let pr = include_str!("pt_render.rs");
        for (name, next) in [
            ("fn run_pt_view(", "fn run_pt_bench("),
            ("fn run_pt_bench(", "fn record_pt_build("),
        ] {
            let body = region(pr, name, next);
            for needle in [
                "PtAssetsGuard::from_assets",
                "PtOneShotGuard::new",
                "allocate_guarded_command_buffer",
                "HostBufferGuard::new",
            ] {
                assert!(body.contains(needle), "{name} 缺少 `{needle}`");
            }
            for banned in [
                "free_command_buffers",
                "destroy_pipeline(",
                "destroy_image(",
                "destroy_image_view",
                "destroy_shader_module",
                "destroy_descriptor_pool",
                "pt_destroy_assets(",
            ] {
                assert!(
                    !body.contains(banned),
                    "{name} 里还有显式 `{banned}` —— 清理应全部交给 Drop 守卫"
                );
            }
        }
    }
}
