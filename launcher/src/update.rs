//! 自动更新：GitHub releases API 检查 + curl 下载 + 解压替换
use std::os::windows::process::CommandExt;

const REPO: &str = "Jerry-Hang/steel-front";

/// 检查最新版本。返回 (tag, zip_url)。错误返回 Err。
pub fn check_latest() -> Result<(String, Option<String>), String> {
    let url = format!("https://api.github.com/repos/{}/releases/latest", REPO);
    let tmp = std::env::temp_dir().join("sf_release.json");
    let cmd = format!(
        "curl.exe -sL -o \"{}\" -H \"User-Agent: steel-front-launcher\" \"{}\"",
        tmp.display(),
        url
    );
    let status = std::process::Command::new("cmd")
        .args(["/C", &cmd])
        .creation_flags(0x08000000)
        .status()
        .map_err(|e| format!("curl 调用失败: {}", e))?;
    if !status.success() {
        return Err("curl 下载失败".to_string());
    }
    let text = std::fs::read_to_string(&tmp).map_err(|_| "无法读取更新信息".to_string())?;
    let (tag, zip_url) = parse_release_json(&text)?;
    Ok((tag, zip_url))
}

/// 从 GitHub `releases/latest` 的紧凑 JSON 里解析 `(tag_name, 资产 zip/exe 的 browser_download_url)`。
///
/// 存在理由（2026-12-15 复核 U-09）：旧实现手算偏移 —— `i + 13`（实际 `"tag_name":"` 长 12）
/// 把 tag 首字符吃掉（`v0.3.0` → `0.3.0`，非 ASCII 首字符还会 panic 在非 char 边界）；
/// `m.0 + 22`（实际 `"browser_download_url":"` 长 24）从 `":"` 中间开始截 ⇒ `zip_url` 恒 None
/// ⇒ **自动更新永远不会下载 zip**。现在统一用「`"key":"` 前缀长度」计算偏移。
fn parse_release_json(text: &str) -> Result<(String, Option<String>), String> {
    let tag = json_string_field(text, "tag_name").unwrap_or_default();
    if tag.is_empty() {
        return Err("仓库暂无发布版本".to_string());
    }
    // assets 里的 .zip / .exe 下载 URL（browser_download_url），取第一个匹配的资产
    let pat = "\"browser_download_url\":\"";
    let mut zip_url: Option<String> = None;
    let mut from = 0usize;
    while let Some(rel) = text[from..].find(pat) {
        let start = from + rel + pat.len();
        let rest = &text[start..];
        let url: String = rest.chars().take_while(|c| *c != '"').collect();
        if url.ends_with(".zip") || url.ends_with(".exe") {
            zip_url = Some(url);
            break;
        }
        from = start + url.len();
    }
    Ok((tag, zip_url))
}

/// 取紧凑 JSON 里第一个 `"key":"..."` 的字符串值。
fn json_string_field(text: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\":\"");
    let i = text.find(&pat)?;
    let rest = &text[i + pat.len()..];
    Some(rest.chars().take_while(|c| *c != '"').collect())
}

/// 在解压目录里找"游戏目录"（含 `steel-front.exe` 的那一层）。
///
/// 发布包有两种历史形态，必须都认：
///   * `game\steel-front.exe`（旧版 v0.1.0 的包结构，也是 `release_dist` 的布局）；
///   * `<tag>\steel-front.exe` 或 `<tag>\game\steel-front.exe`（如果将来打成带一层目录的 zip）。
fn find_game_dir(root: &std::path::Path) -> Option<std::path::PathBuf> {
    let has_exe = |p: &std::path::Path| p.join("steel-front.exe").is_file();
    if has_exe(root) {
        return Some(root.to_path_buf());
    }
    let direct = root.join("game");
    if has_exe(&direct) {
        return Some(direct);
    }
    if let Ok(entries) = std::fs::read_dir(root) {
        for entry in entries.flatten() {
            let p = entry.path();
            if !p.is_dir() {
                continue;
            }
            if has_exe(&p) {
                return Some(p);
            }
            let nested = p.join("game");
            if has_exe(&nested) {
                return Some(nested);
            }
        }
    }
    None
}

/// 下载并替换游戏。zip_url 为 releases 资产 zip；解压到游戏目录（备份旧文件）。
pub fn download_and_apply(zip_url: &str, game_dir: &str) -> Result<(), String> {
    let tmp_zip = std::env::temp_dir().join("sf_update.zip");
    let tmp_extract = std::env::temp_dir().join("sf_update_extract");
    let _ = std::fs::remove_dir_all(&tmp_extract);
    let _ = std::fs::create_dir_all(&tmp_extract);
    let cmd = format!(
        "curl.exe -sL -o \"{}\" -H \"User-Agent: steel-front-launcher\" \"{}\"",
        tmp_zip.display(),
        zip_url
    );
    let status = std::process::Command::new("cmd")
        .args(["/C", &cmd])
        .creation_flags(0x08000000)
        .status()
        .map_err(|e| format!("下载失败: {}", e))?;
    if !status.success() || !tmp_zip.exists() {
        return Err("下载失败".to_string());
    }
    // 解压
    let status = std::process::Command::new("tar")
        .args(["-xf", tmp_zip.to_str().unwrap_or(""), "-C", tmp_extract.to_str().unwrap_or("")])
        .status()
        .map_err(|e| format!("解压失败: {}", e))?;
    if !status.success() {
        return Err("更新包解压失败".to_string());
    }
    let exe_src = find_game_dir(&tmp_extract).ok_or("更新包中未找到游戏")?;
    // 备份当前游戏（防回滚）
    let backup = std::path::Path::new(game_dir).join("backup_pre_update");
    let _ = std::fs::remove_dir_all(&backup);
    let _ = crate::install::copy_dir_all_public(std::path::Path::new(game_dir), &backup);
    // 复制新文件（覆盖）
    let _ = crate::install::copy_dir_all_public(&exe_src, std::path::Path::new(game_dir));
    let _ = std::fs::remove_dir_all(&backup);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::parse_release_json;

    /// 真实 GitHub `releases/latest` 紧凑 JSON 形态（去掉无关字段；第一条资产不是 zip）。
    const SAMPLE: &str = r#"{"url":"https://api.github.com/repos/Jerry-Hang/steel-front/releases/481904534","tag_name":"v0.3.0","name":"Steel Front v0.3.0 (Windows)","draft":false,"prerelease":false,"assets":[{"url":"https://api.github.com/repos/Jerry-Hang/steel-front/releases/assets/1","name":"notes.txt","browser_download_url":"https://github.com/Jerry-Hang/steel-front/releases/download/v0.3.0/notes.txt"},{"url":"https://api.github.com/repos/Jerry-Hang/steel-front/releases/assets/2","name":"steel-front-v0.3.0.zip","browser_download_url":"https://github.com/Jerry-Hang/steel-front/releases/download/v0.3.0/steel-front-v0.3.0.zip"}]}"#;

    /// 旧实现手算偏移 off-by-one：tag 丢首字符、zip_url 恒 None ⇒ 自动更新永不下载（2026-12-15 复核 U-09）。
    /// 反向验证（手工）：把 `json_string_field` 里的 `i + pat.len()` 改成 `i + pat.len() + 1`
    /// ⇒ tag 变 `0.3.0`，本判据红。
    #[test]
    fn parses_tag_and_zip_asset_url_from_release_json() {
        let (tag, zip) = parse_release_json(SAMPLE).expect("应能解析");
        assert_eq!(tag, "v0.3.0", "tag 不能丢首字符（旧实现 i+13 丢 v）");
        assert_eq!(
            zip.as_deref(),
            Some("https://github.com/Jerry-Hang/steel-front/releases/download/v0.3.0/steel-front-v0.3.0.zip"),
            "必须从 browser_download_url 正确切出 zip 资产 URL（旧实现 +22 从中间截断）"
        );
    }

    #[test]
    fn reports_missing_tag_as_error() {
        let err = parse_release_json("{}").expect_err("没有 tag_name 应报错");
        assert!(err.contains("暂无发布版本"), "错误文案：{err}");
    }
}