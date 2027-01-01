//! 资产列表（引擎化 P3h，见 `docs/ENGINE-PLAN.md`）。
//!
//! 编辑器要能"看见目录里有哪些模型"。这一层只做三件事，且都做成**纯函数 + 一个扫描入口**：
//! 排序、分屏、选中。绘制由 `editor` 负责（复用同一套 quad + 点阵文本）。
//!
//! 🔴 **目录列举必须走 `AssetSource`**，不许 `std::fs`：仓库有一条架构判据
//! （`only_the_abstraction_and_non_asset_files_use_std_fs_in_production`）看着这件事，
//! 而且 Android 上 `AAssetManager` 根本不走 `std::fs`。
//!
//! **三条三态约定**（仓库教训 46）：`scan` 返回 `Result`，
//! 目录不存在/读不了 ⇒ `Err`，**不是空列表** —— "扫到 0 个"和"没扫成"必须能分开，
//! 否则编辑器会安静地显示一个空列表，而人以为"这个目录就是空的"。

/// 一条资产条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetEntry {
    /// 文件名（不含目录），用于显示。
    pub name: String,
    /// 完整相对路径（`assets/props/x.glb`），用于加载。
    pub path: String,
}

/// 列表状态：条目表 + 当前屏 + 选中下标（全局下标，不是屏内下标）。
#[derive(Debug, Clone)]
pub struct AssetBrowser {
    entries: Vec<AssetEntry>,
    page: usize,
    per_page: usize,
    selected: usize,
    /// 过滤子串（第 31 批；`None` = 未过滤）。只影响面板"空表"时的提示文案。
    filter: Option<String>,
}

impl AssetBrowser {
    /// 从一条路径列表构建（已排序，保证每次打开顺序一致 —— 文件系统的读目录顺序不保证）。
    pub fn from_paths(paths: Vec<String>, per_page: usize) -> Self {
        let mut entries: Vec<AssetEntry> = paths
            .into_iter()
            .filter(|p| p.to_ascii_lowercase().ends_with(".glb"))
            .map(|path| {
                let name = path.rsplit('/').next().unwrap_or(&path).to_string();
                AssetEntry { name, path }
            })
            .collect();
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        AssetBrowser {
            entries,
            page: 0,
            per_page: per_page.max(1),
            selected: 0,
            filter: None,
        }
    }

    /// **按路径子串过滤**（第 31 批；大小写不敏感）。返回新的资产列表：命中项保持原排序，
    /// 屏号/选中回到 0；空子串 = 原样克隆（末返回 `filter=None` 的副本，不把空串记成过滤条件）。
    /// 过滤后为空时 `panel_lines` 输出「资产：无匹配（…）」—— 与"空目录"区分开（三态约定）。
    pub fn filtered(&self, needle: &str) -> Self {
        let needle_l = needle.trim().to_ascii_lowercase();
        if needle_l.is_empty() {
            let mut c = self.clone();
            c.filter = None;
            return c;
        }
        let entries: Vec<AssetEntry> = if true { // asset_filter_match
            self.entries
                .iter()
                .filter(|e| e.path.to_ascii_lowercase().contains(&needle_l))
                .cloned()
                .collect()
        } else {
            self.entries.clone()
        };
        AssetBrowser {
            entries,
            page: 0,
            per_page: self.per_page,
            selected: 0,
            filter: Some(needle.trim().to_string()),
        }
    }

    /// 扫描一个目录。目录读不了 ⇒ `Err`（**不是空表**）。
    pub fn scan(dir: &str, per_page: usize) -> Result<Self, String> {
        let paths = crate::engine::asset_source::global().list_dir(dir)?;
        Ok(Self::from_paths(paths, per_page))
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn page(&self) -> usize {
        self.page
    }

    pub fn page_count(&self) -> usize {
        self.entries.len().div_ceil(self.per_page).max(1)
    }

    pub fn selected(&self) -> Option<&AssetEntry> {
        self.entries.get(self.selected)
    }

    /// 全表下标取条目（跨屏用；面板点击要把"屏内下标"换算成它）。
    pub fn entry_at(&self, idx: usize) -> Option<&AssetEntry> {
        self.entries.get(idx)
    }

    /// 当前是否带过滤（第 57 批：`filtered()` 有损，换/清过滤前要判断是否需重扫全表）。
    pub fn has_filter(&self) -> bool {
        self.filter.is_some()
    }

    /// 当前过滤子串（`None` = 未过滤；第 71 批：面板表头与资产命令回执要如实报出）。
    pub fn filter(&self) -> Option<&str> {
        self.filter.as_deref()
    }

    /// 选中指定**全局下标**并让屏跟随（点击面板条目用；越界返回 false 且不改状态）。
    ///
    /// `>` 标记与 `selected()` 都读 `selected` ⇒ 点击后不写回就会出现
    /// "放下的模型是第 7 条、面板却还标着第 0 条"。屏号与 `move_selection` 同一套算法。
    pub fn select_index(&mut self, idx: usize) -> bool {
        if idx >= self.entries.len() {
            return false;
        }
        self.selected = idx;
        self.page = idx / self.per_page;
        true
    }

    /// 每屏条数。
    ///
    /// 🔴 **必须由列表自己提供**，不许调用方再写一遍（我曾在这里硬编码 `8`，
    /// 而 `per_page` 是列表自己的状态）—— 两者一旦分叉，点击会选中**另一条**资产，
    /// 表现为"点上去放错了模型"，而两边各自看都"对"。
    pub fn per_page(&self) -> usize {
        self.per_page
    }

    pub fn selected_index(&self) -> usize {
        self.selected
    }

    /// 当前屏要显示的条目（屏内切片）。
    pub fn page_entries(&self) -> &[AssetEntry] {
        let start = (self.page * self.per_page).min(self.entries.len());
        let end = (start + self.per_page).min(self.entries.len());
        &self.entries[start..end]
    }

    /// 翻屏：**循环**（最后一屏的下一屏是第一屏）。空表时停在 0 屏。
    pub fn next_page(&mut self) {
        if self.entries.is_empty() {
            self.page = 0;
            return;
        }
        self.page = (self.page + 1) % self.page_count();
    }

    pub fn prev_page(&mut self) {
        if self.entries.is_empty() {
            self.page = 0;
            return;
        }
        let n = self.page_count();
        self.page = (self.page + n - 1) % n;
    }

    /// 在**全表**上移动选中项（跨屏，循环）。选中项始终跟着屏走 ——
    /// 否则会出现"选中在第 3 屏、屏幕显示第 1 屏"的错位。
    pub fn move_selection(&mut self, delta: isize) {
        if self.entries.is_empty() {
            self.selected = 0;
            return;
        }
        let n = self.entries.len() as isize;
        self.selected = (((self.selected as isize + delta) % n + n) % n) as usize;
        self.page = self.selected / self.per_page;
    }

    /// 面板要显示的行（含表头与屏码）。纯函数 ⇒ 判据能逐字比。
    pub fn panel_lines(&self) -> Vec<String> {
        if self.entries.is_empty() {
            return match &self.filter {
                Some(f) => vec![format!("资产：无匹配（{f}）")],
                None => vec!["资产：空目录".to_string()],
            };
        }
        // 第 50 批（E3）：表头带翻屏提示（`PageUp`/`PageDown` 绑定见 editor 键位表）。
        // 提示只在放得下时才追加；内容区宽度来自 `editor::ASSET_PANEL_INNER_W`（与绘制同源），
        // 计数很大时宁可丢提示，也不许把字画到面板外。
        let mut head = format!(
            "资产 {}/{} 屏 共{}",
            self.page + 1,
            self.page_count(),
            self.entries.len()
        );
        // 第 71 批（E3 资产管线）：列表带过滤时把过滤子串挂在表头上 —— 否则被过滤后的
        // 少量条目会被当成「工程里就这些」。放不下就退回不带标记的表头（不许画到面板外）。
        if let Some(f) = &self.filter {
            let tagged = format!(
                "资产[{f}] {}/{} 屏 共{}",
                self.page + 1,
                self.page_count(),
                self.entries.len()
            );
            if crate::ui::text_width(&tagged, 2.0) <= crate::engine::editor::ASSET_PANEL_INNER_W {
                head = tagged;
            }
        }
        let with_hint = format!("{head} PgUp/Dn");
        if crate::ui::text_width(&with_hint, 2.0)
            <= crate::engine::editor::ASSET_PANEL_INNER_W
        {
            head = with_hint;
        }
        let mut out = vec![head];
        for (i, e) in self.page_entries().iter().enumerate() {
            let idx = self.page * self.per_page + i;
            let mark = if idx == self.selected { ">" } else { " " };
            // 名字截断到 22 字符：面板宽度固定，长文件名会把整行挤出去
            let name: String = e.name.chars().take(22).collect();
            out.push(format!("{mark}{name}"));
        }
        out
    }
}

/// 第 74 批（E3 资产管线）：工程切换后按当前基准目录重扫资产列表（保留每屏数）——
/// `project.load` 会把 `project_base_dir` 换到新工程目录，旧列表不能继续指着上一个工程的资产。
pub fn rescan_for_project_base(
    base: Option<&std::path::Path>,
    per_page: usize,
) -> Result<AssetBrowser, String> {
    let dir = crate::engine::asset_source::project_dir_or_default(base, "assets/props");
    AssetBrowser::scan(&dir, per_page)
}

#[cfg(test)]
mod tests {
    /// 🔴 **屏内下标 → 全局下标**必须用**列表自己的** `per_page()`，不许调用方另写一个数。
    ///
    /// 反向验证：把 `per_page()` 改成恒返回 8 而构造时用 4 ⇒ 下面第 2 屏的断言红。
    /// （真实事故形态：点击选中了另一条资产，表现为"点上去放错模型"，两边各自看都对。）
    #[test]
    fn per_page_comes_from_the_browser_not_the_caller() {
        let mut b = AssetBrowser::from_paths(paths(10), 4);
        assert_eq!(b.per_page(), 4, "per_page 要如实报告构造值");
        assert_eq!(b.page_count(), 3, "10 条 / 每屏 4 条 = 3 屏");
        b.next_page(); // 第 2 屏（下标从 0 起：page=1）
        assert_eq!(b.page(), 1);
        // 第 2 屏的第 0 条 = 全局第 4 条
        let global = b.page() * b.per_page() + 0;
        assert_eq!(
            b.entry_at(global).map(|e| e.name.clone()),
            Some("m04.glb".to_string()),
            "屏内下标换算必须用列表自己的 per_page"
        );
    }


    use super::*;

    fn paths(n: usize) -> Vec<String> {
        (0..n)
            .map(|i| format!("assets/props/m{:02}.glb", i))
            .collect()
    }

    /// 🔴 排序必须确定：文件系统的读目录顺序**不保证**，不排序每次打开顺序都可能变。
    /// 反向验证：删掉 `entries.sort_by` ⇒ 这条红。注意输入要**故意乱序**。
    #[test]
    fn browser_sorts_entries_deterministically() {
        let mut p = paths(4);
        p.reverse(); // 故意乱序
        let b = AssetBrowser::from_paths(p, 2);
        let names: Vec<&str> = b.page_entries().iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["m00.glb", "m01.glb"], "第一屏必须按名字升序");
        let b2 = AssetBrowser::from_paths(paths(4), 2);
        assert_eq!(
            b.page_entries(),
            b2.page_entries(),
            "同样的输入（哪担心顺序不同）必须得到同样的表"
        );
    }

    /// 只收 `.glb`：目录里可能有 LOD 的 `.glb` 与别的杂项，非 glb 一律过滤。
    #[test]
    fn browser_keeps_only_glb() {
        let p = vec![
            "assets/props/a.glb".to_string(),
            "assets/props/readme.txt".to_string(),
            "assets/props/b.GLB".to_string(),
        ];
        let b = AssetBrowser::from_paths(p, 10);
        assert_eq!(b.len(), 2, "应只留两个 glb（大小写不敏感）");
    }

    /// 🔴 翻屏是**循环**的，且 page_count 至少为 1（空表也要能算屏数，否则除零）。
    /// 反向验证：把 `% self.page_count()` 去掉（直接 +1）⇒ 最后一屏翻过头，红。
    #[test]
    fn browser_paging_wraps_and_never_divides_by_zero() {
        let mut b = AssetBrowser::from_paths(paths(5), 2);
        assert_eq!(b.page_count(), 3);
        b.next_page();
        b.next_page();
        assert_eq!(b.page(), 2, "第三屏");
        b.next_page();
        assert_eq!(b.page(), 0, "最后一屏的下一屏是第一屏");
        b.prev_page();
        assert_eq!(b.page(), 2, "第一屏的上一屏是最后一屏");

        let mut empty = AssetBrowser::from_paths(vec![], 2);
        assert_eq!(empty.page_count(), 1, "空表也要算 1 屏");
        empty.next_page();
        assert_eq!(empty.page(), 0);
    }

    /// 🔴 选中项跨屏移动时，**屏要跟着走** —— 否则会"选中在第 3 屏、屏幕显示第 1 屏"。
    #[test]
    fn browser_selection_drags_the_page_along() {
        let mut b = AssetBrowser::from_paths(paths(5), 2);
        assert_eq!(b.page(), 0);
        b.move_selection(3); // 选中第 4 个（下标 3）⇒ 第 2 屏
        assert_eq!(b.selected_index(), 3);
        assert_eq!(b.page(), 1, "屏必须跟着选中项走");
        b.move_selection(-4); // 跨 0 回绕到最后一个
        assert_eq!(b.selected_index(), 4);
        assert_eq!(b.page(), 2);
    }

    /// 面板文字必须标出选中项，且行数 = 表头 + 当屏条目数。
    #[test]
    fn browser_panel_lines_mark_the_selection() {
        let mut b = AssetBrowser::from_paths(paths(3), 2);
        b.move_selection(1);
        let lines = b.panel_lines();
        assert_eq!(lines.len(), 3, "表头 + 2 条：{lines:?}");
        assert!(lines[0].contains("1/2 屏"), "表头要有屏码：{}", lines[0]);
        assert!(lines[1].starts_with(' '), "未选中的行不带标记：{}", lines[1]);
        assert!(lines[2].starts_with('>'), "选中的行带 > ：{}", lines[2]);
    }
    /// 第 50 批（E3）：表头在常用计数下带翻屏提示（PgUp/Dn），
    /// 计数很大时提示让位、表头仍不越出面板内容区。
    ///
    /// 反向验证：把 `asset_browser.rs` 表头提示判定里的 `let with_hint = format!("{head} PgUp/Dn");`
    /// 改成 `let with_hint = format!("{head}");` ⇒ 常用计数下缺提示，断言红。
    #[test]
    fn browser_panel_header_keeps_page_hint_inside_the_panel() {
        for n in [1usize, 5, 12, 123] {
            let b = AssetBrowser::from_paths(paths(n), 2);
            let head = &b.panel_lines()[0];
            assert!(head.contains("PgUp/Dn"), "n={n} 表头缺翻屏提示：{head}");
            let w = crate::ui::text_width(head, 2.0);
            assert!(
                w <= crate::engine::editor::ASSET_PANEL_INNER_W,
                "n={n} 表头宽 {w} 越出面板内容区"
            );
        }
        let huge = AssetBrowser::from_paths(paths(20000), 2);
        let head = &huge.panel_lines()[0];
        assert!(!head.contains("PgUp/Dn"), "放不下还带提示：{head}");
        assert!(
            crate::ui::text_width(head, 2.0)
                <= crate::engine::editor::ASSET_PANEL_INNER_W,
            "大计数表头也越界：{head}"
        );
    }

    /// 第 52 批（E3）：点击资产条目的选中下标写回 `selected`，`>` 标记与屏号跟随；
    /// 越界不改状态；并校验 app_window 的点击路径真的调用 `select_index(global)`。
    ///
    /// 反向验证：把 `asset_browser.rs` 的 `self.page = idx / self.per_page;`
    /// 改成 `self.page = 0;` ⇒ 跨屏选中的屏号断言红。
    #[test]
    fn browser_select_index_moves_marker_and_page_for_clicks() {
        let mut b = AssetBrowser::from_paths(paths(9), 4);
        assert!(b.select_index(7));
        assert_eq!(b.selected_index(), 7);
        assert_eq!(b.page(), 1, "屏必须跟着选中项走");
        let lines = b.panel_lines();
        assert!(
            lines[4].starts_with('>'),
            "第 2 屏第 4 条应带 >：{:?}",
            lines
        );
        assert!(!b.select_index(9), "越界下标必须拒绝");
        assert_eq!(b.selected_index(), 7, "越界不许改选中");
        assert_eq!(b.page(), 1, "越界不许改屏号");
        let window = include_str!("../app_window.rs");
        assert!(
            window.contains("b.select_index(global)"),
            "点击资产面板的路径没有写回选中下标"
        );
    }


}

