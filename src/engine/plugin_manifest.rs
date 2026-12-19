//! 插件清单（P7）：`plugins/<name>/plugin.toml` —— 数据驱动的**启停 + 注册声明**。
//!
//! 格式（零依赖、严格子集；`#` 起注释）：
//!
//! ```toml
//! name = "debug"
//! enabled = true
//! asset_types = ["glb"]
//! commands = ["asset.import", "scene.count"]
//! ```
//!
//! - `name` 必填，且必须与所在目录名一致；
//! - `enabled` 缺省 true（false ⇒ 启动时不安装该插件）；
//! - `asset_types` / `commands` 缺省空数组，是**声明**：装上后必须在注册表里真的查得到
//!   （拼错 / 过期 ⇒ 报错，不静默忽略 —— 见 `validate_declaration`）；
//! - 未知键、缺 `name`、类型错、重复键、同一行两条键、字符串转义 ⇒ Err。
//!
//! 说明：这里只做「读清单」，装不装 / 怎么校验由 `plugin.rs::install_builtin_plugins` 决定。

use crate::engine::plugin::PluginRegistry;

/// 一条清单的解析结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginManifest {
    pub name: String,
    pub enabled: bool,
    /// 该插件注册的资产导入器扩展名（`asset.import` 按扩展名分派）。
    pub asset_types: Vec<String>,
    /// 该插件注册的命令名（编辑器按钮与 AI 接口共用同一张命令表）。
    pub commands: Vec<String>,
}

fn line_no(chars: &[char], pos: usize) -> usize {
    1 + chars[..pos.min(chars.len())]
        .iter()
        .filter(|c| **c == '\n')
        .count()
}

fn skip_ws_comments(chars: &[char], i: &mut usize) {
    loop {
        while *i < chars.len() && chars[*i].is_whitespace() {
            *i += 1;
        }
        if *i < chars.len() && chars[*i] == '#' {
            while *i < chars.len() && chars[*i] != '\n' {
                *i += 1;
            }
            continue;
        }
        break;
    }
}

fn skip_hspace(chars: &[char], i: &mut usize) {
    while *i < chars.len() && (chars[*i] == ' ' || chars[*i] == '\t') {
        *i += 1;
    }
}

/// 双引号字符串（不支持转义 —— 插件名 / 命令名里没有转义需求，遇到 `\` 直接报错）。
fn parse_string(chars: &[char], i: &mut usize) -> Result<String, String> {
    if chars.get(*i) != Some(&'"') {
        return Err(format!("第 {} 行：应为双引号字符串", line_no(chars, *i)));
    }
    *i += 1;
    let start = *i;
    while *i < chars.len() && chars[*i] != '"' {
        if chars[*i] == '\n' {
            return Err(format!("第 {} 行：字符串没有闭合", line_no(chars, start)));
        }
        if chars[*i] == '\\' {
            return Err(format!("第 {} 行：不支持转义字符", line_no(chars, *i)));
        }
        *i += 1;
    }
    if *i >= chars.len() {
        return Err(format!("第 {} 行：字符串没有闭合", line_no(chars, start)));
    }
    let s: String = chars[start..*i].iter().collect();
    *i += 1;
    Ok(s)
}

/// 字符串数组：**允许跨行**（每行一个名字也行）、行内注释，以及末尾多一个 `,`。
fn parse_string_array(chars: &[char], i: &mut usize) -> Result<Vec<String>, String> {
    if chars.get(*i) != Some(&'[') {
        return Err(format!(
            "第 {} 行：应为 [\"…\"] 字符串数组",
            line_no(chars, *i)
        ));
    }
    *i += 1;
    let mut out = Vec::new();
    loop {
        skip_ws_comments(chars, i);
        match chars.get(*i) {
            Some(']') => {
                *i += 1;
                break;
            }
            Some(_) => {
                out.push(parse_string(chars, i).map_err(|e| format!("{e}（数组元素）"))?);
                skip_ws_comments(chars, i);
                match chars.get(*i) {
                    Some(',') => {
                        *i += 1;
                    }
                    Some(']') => {
                        *i += 1;
                        break;
                    }
                    Some(_) => {
                        return Err(format!(
                            "第 {} 行：数组元素之间应为 , 或 ]",
                            line_no(chars, *i)
                        ))
                    }
                    None => {
                        return Err(format!("第 {} 行：数组没有闭合", line_no(chars, *i)))
                    }
                }
            }
            None => return Err(format!("第 {} 行：数组没有闭合", line_no(chars, *i))),
        }
    }
    Ok(out)
}

/// 解析清单文本。失败一律带行号（除"缺 name"这种整体性错误）。
pub fn parse_manifest(text: &str) -> Result<PluginManifest, String> {
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0usize;
    let mut name: Option<String> = None;
    let mut enabled: Option<bool> = None;
    let mut asset_types: Option<Vec<String>> = None;
    let mut commands: Option<Vec<String>> = None;
    loop {
        skip_ws_comments(&chars, &mut i);
        if i >= chars.len() {
            break;
        }
        let key_line = line_no(&chars, i);
        let start = i;
        while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
            i += 1;
        }
        let key: String = chars[start..i].iter().collect();
        if key.is_empty() {
            return Err(format!("第 {key_line} 行：应为键名"));
        }
        skip_hspace(&chars, &mut i);
        if chars.get(i) != Some(&'=') {
            return Err(format!("第 {key_line} 行：键 {key} 后面应为 ="));
        }
        i += 1;
        skip_hspace(&chars, &mut i);
        match key.as_str() {
            "name" => {
                if name.is_some() {
                    return Err(format!("第 {key_line} 行：重复键 name"));
                }
                name = Some(parse_string(&chars, &mut i)?);
            }
            "enabled" => {
                if enabled.is_some() {
                    return Err(format!("第 {key_line} 行：重复键 enabled"));
                }
                let word: String = chars[i..]
                    .iter()
                    .take_while(|c| c.is_ascii_alphabetic())
                    .collect();
                if word == "true" || word == "false" {
                    i += word.len();
                    enabled = Some(word == "true");
                } else {
                    return Err(format!("第 {key_line} 行：enabled 只能是 true 或 false"));
                }
            }
            "asset_types" => {
                if asset_types.is_some() {
                    return Err(format!("第 {key_line} 行：重复键 asset_types"));
                }
                asset_types = Some(parse_string_array(&chars, &mut i)?);
            }
            "commands" => {
                if commands.is_some() {
                    return Err(format!("第 {key_line} 行：重复键 commands"));
                }
                commands = Some(parse_string_array(&chars, &mut i)?);
            }
            other => return Err(format!("第 {key_line} 行：未知键 {other}")),
        }
        // 值之后只允许行内空白 + 可选注释，然后换行或 EOF
        skip_hspace(&chars, &mut i);
        if i < chars.len() && chars[i] == '#' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
        }
        // CRLF 的 \r 也接受（其余杂字符 = 报错）
        if i < chars.len() && chars[i] == '\r' {
            i += 1;
        }
        if i < chars.len() && chars[i] == '\n' {
            i += 1;
        } else if i < chars.len() {
            return Err(format!(
                "第 {} 行：一行只允许一条 key = value（缺换行或多了字符）",
                line_no(&chars, i)
            ));
        }
    }
    let name = name.ok_or_else(|| "清单缺 name（必须写在 plugin.toml 里）".to_string())?;
    if name.trim().is_empty() {
        return Err("name 不能为空".to_string());
    }
    Ok(PluginManifest {
        name,
        enabled: enabled.unwrap_or(true),
        asset_types: asset_types.unwrap_or_default(),
        commands: commands.unwrap_or_default(),
    })
}

/// 读一个插件根目录：`<dir>/<name>/plugin.toml`（只扫一层子目录，按名字排序）。
///
/// - 目录不存在 ⇒ `Ok(空)`（没有清单 = 全部内置插件默认启用，向后兼容）；
/// - 某个子目录缺 `plugin.toml`、清单解析失败、`name` 与目录名不一致 ⇒ Err（fail-closed）。
pub fn load_manifests(dir: &std::path::Path) -> Result<Vec<PluginManifest>, String> {
    if !dir.exists() {
        return Ok(Vec::new());
    }
    if !dir.is_dir() {
        return Err(format!("{} 不是目录", dir.display()));
    }
    let rd = std::fs::read_dir(dir).map_err(|e| format!("读不到插件目录 {}：{e}", dir.display()))?;
    let mut entries: Vec<std::fs::DirEntry> = rd.filter_map(|e| e.ok()).collect();
    entries.sort_by_key(|e| e.file_name());
    let mut out = Vec::new();
    for e in entries {
        let path = e.path();
        if !path.is_dir() {
            continue;
        }
        let manifest_path = path.join("plugin.toml");
        if !manifest_path.is_file() {
            return Err(format!("{} 缺 plugin.toml", path.display()));
        }
        let text = std::fs::read_to_string(&manifest_path)
            .map_err(|e| format!("读不到 {}：{e}", manifest_path.display()))?;
        let m = parse_manifest(&text).map_err(|e| format!("{}：{e}", manifest_path.display()))?;
        let dir_name = e.file_name().to_string_lossy().into_owned();
        if m.name != dir_name {
            return Err(format!(
                "{}：name = {} 与目录名 {} 不一致",
                manifest_path.display(),
                m.name,
                dir_name
            ));
        }
        out.push(m);
    }
    Ok(out)
}

/// 校验已安装插件的声明：`commands` 的每个名字都必须在命令表里，`asset_types` 的每个扩展名
/// 都必须在导入器表里。缺失项**一次全部列出**（不报第一项就停，方便一次改完）。
pub fn validate_declaration(m: &PluginManifest, reg: &PluginRegistry) -> Result<(), String> {
    let mut missing: Vec<String> = Vec::new();
    let cmd_names = reg.command_names();
    for c in &m.commands {
        if !cmd_names.iter().any(|n| *n == c.as_str()) {
            missing.push(format!("命令 {c}"));
        }
    }
    let exts = reg.importer_extensions();
    for t in &m.asset_types {
        if !exts.iter().any(|e| e.eq_ignore_ascii_case(t)) {
            missing.push(format!("资产类型 {t}"));
        }
    }
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "清单 plugins/{}/plugin.toml 声明了未注册的项：{}",
            m.name,
            missing.join("、")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 清单解析：四个字段、跨行数组 + 行内注释、缺省值、CRLF。
    #[test]
    fn manifest_parses_all_fields_and_multiline_arrays() {
        let text = "# 文件头注释\nname = \"demo\"\nenabled = false\nasset_types = [\"glb\"]\ncommands = [\n  \"a.b\", # 行内注释\n  \"c.d\",\n]\n";
        let m = parse_manifest(text).expect("合法清单应解析成功");
        assert_eq!(m.name, "demo");
        assert!(!m.enabled);
        assert_eq!(m.asset_types, vec!["glb"]);
        assert_eq!(m.commands, vec!["a.b", "c.d"]);

        let m2 = parse_manifest("name = \"x\"\n").unwrap();
        assert!(m2.enabled, "enabled 缺省 true");
        assert!(m2.asset_types.is_empty());
        assert!(m2.commands.is_empty());

        let m3 = parse_manifest("name = \"y\"\r\nenabled = true\r\n").unwrap();
        assert_eq!(m3.name, "y");
        assert!(m3.enabled);
    }

    /// 清单解析 fail-closed：未知键 / 缺 name / 类型错 / 重复键 / 不闭合 / 转义 / 一行两条。
    #[test]
    fn manifest_rejects_unknown_keys_bad_types_and_garbage() {
        for (bad, why) in [
            ("name = \"x\"\nfrobnicate = 1\n", "未知键"),
            ("enabled = true\n", "缺 name"),
            ("name = \"x\"\nenabled = yes\n", "enabled 只能是"),
            ("name = \"x\"\ncommands = [\"a.b\"\n", "没有闭合"),
            ("name = \"x\"\ncommands = [a.b]\n", "双引号"),
            ("name = \"x\"\nname = \"y\"\n", "重复键"),
            ("name = x\n", "双引号"),
            ("name = \"x\" commands = []\n", "一行只允许一条"),
            ("name = \"x\\\"y\"\n", "转义"),
            ("name = \"x\"\ncommands = [\"a\"] [\"b\"]\n", "一行只允许一条"),
            ("name = \"x\"\ncommands = [\"a\" \"b\"]\n", "数组元素之间"),
        ] {
            let e = parse_manifest(bad).expect_err(&format!("该输入必须报错：{bad:?}"));
            assert!(
                e.contains(why),
                "输入 {bad:?} 的错误应含「{why}」，实际：{e}"
            );
        }
    }

    /// 清单目录：目录名与 name 必须一致；缺 plugin.toml 报错；目录不存在 = 空（默认启用）。
    #[test]
    fn load_manifests_checks_directory_name_and_missing_file() {
        let base = std::env::temp_dir().join(format!("sf_manifest_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("good")).unwrap();
        std::fs::write(base.join("good/plugin.toml"), "name = \"good\"\n").unwrap();
        let ms = load_manifests(&base).unwrap();
        assert_eq!(ms.len(), 1);
        assert_eq!(ms[0].name, "good");
        assert!(load_manifests(&base.join("nope")).unwrap().is_empty());

        std::fs::create_dir_all(base.join("other")).unwrap();
        std::fs::write(base.join("other/plugin.toml"), "name = \"good\"\n").unwrap();
        let e = load_manifests(&base).unwrap_err();
        assert!(e.contains("不一致"), "{e}");

        let _ = std::fs::remove_dir_all(base.join("other"));
        std::fs::create_dir_all(base.join("empty")).unwrap();
        let e = load_manifests(&base).unwrap_err();
        assert!(e.contains("缺 plugin.toml"), "{e}");

        let _ = std::fs::remove_dir_all(&base);
    }
}
