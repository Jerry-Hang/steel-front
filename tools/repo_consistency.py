#!/usr/bin/env python3
"""提交自洽闸门（Steel Front）：验证着色器源码与仓库内 `.spv` 产物及清单自洽。

三步检查（绝不删除任何 `.spv`）：
  1) touch `build.rs`（以及存在的 `build_spv_rt.rs`）后运行 `cargo build --release`（测算耗时）；
  2) 比对构建前后 `git status --porcelain -- assets/`：构建不得改动任何已跟踪的 `.spv`；
  3) 调用 `spv_check.py` 比对清单与磁盘，要求 `rc == 0`。

三态退出（教训 46）：
  0 = 自洽（构建未改脏 `assets/` 且全部 `.spv` 匹配 `tools/spv_manifest.txt`）
  1 = 不自洽（构建修改了 `.spv`、编译失败或清单漂移；逐项打印 `<spv> <- <源>` 与期望/实际）
  2 = 没跑成（缺少 `cargo`、`git`、清单或不在完整仓库内）

用法：
  python3 tools/repo_consistency.py              # 对当前仓库跑全套 3 步检查
  python3 tools/repo_consistency.py --self-test  # 隔离临时仓自测 0 / 1 / 2 三态结局
"""

import importlib.util
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.stdout.reconfigure(encoding="utf-8", errors="replace")

ROOT = Path(__file__).resolve().parent.parent

SPV_SOURCES = {
    "assets/triangle.vert.spv": "build.rs::VERTEX_SHADER_WGSL",
    "assets/triangle.frag.spv": "build.rs::FRAGMENT_SHADER_WGSL",
    "assets/mesh.spv": "build.rs::MESH_SHADER_WGSL",
    "assets/hud.vert.spv": "build.rs::HUD_VERTEX_SHADER_WGSL",
    "assets/hud.frag.spv": "build.rs::HUD_FRAGMENT_SHADER_WGSL",
    "assets/shadow.vert.spv": "build.rs::SHADOW_VERTEX_SHADER_WGSL",
    "assets/shadow.frag.spv": "build.rs::SHADOW_FRAGMENT_SHADER_WGSL",
    "assets/rt/pt_panorama.spv": "assets/rt/pt_panorama.glsl (scripts/compile_pt.ps1 / .sh)",
}


def _load_spv_check():
    spec = importlib.util.spec_from_file_location(
        "spv_check", Path(__file__).resolve().parent / "spv_check.py"
    )
    if spec is None or spec.loader is None:
        return None
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def _parse_porcelain_assets(stdout: str) -> dict[str, str]:
    entries: dict[str, str] = {}
    for line in stdout.splitlines():
        if len(line) < 4:
            continue
        code = line[:2]
        raw_path = line[3:].strip()
        if " -> " in raw_path:
            raw_path = raw_path.split(" -> ", 1)[1].strip()
        if raw_path.startswith('"') and raw_path.endswith('"') and len(raw_path) >= 2:
            raw_path = raw_path[1:-1]
        norm = raw_path.replace("\\", "/")
        entries[norm] = code
    return entries


def _git_assets_status(root: Path, run_git=None) -> tuple[int, dict[str, str], str]:
    if run_git is not None:
        rc, out, err = run_git(root)
        if rc != 0:
            return 2, {}, f"repo_consistency: 没跑成 —— git status 失败: {err.strip()}"
        return 0, _parse_porcelain_assets(out), ""

    if shutil.which("git") is None:
        return 2, {}, "repo_consistency: 没跑成 —— 未找到 git 命令"
    try:
        r = subprocess.run(
            ["git", "-C", str(root), "status", "--porcelain", "--", "assets/"],
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
        )
    except OSError as e:
        return 2, {}, f"repo_consistency: 没跑成 —— 无法启动 git: {e}"
    if r.returncode != 0:
        return 2, {}, f"repo_consistency: 没跑成 —— git status 返回 {r.returncode}: {r.stderr.strip()}"
    return 0, _parse_porcelain_assets(r.stdout), ""


def _touch_build_inputs(root: Path) -> list[str]:
    touched = []
    for name in ("build.rs", "build_spv_rt.rs"):
        p = root / name
        if p.is_file():
            os.utime(p, None)
            touched.append(name)
    return touched


def _parse_spv_drift_paths(spv_lines: list[str]) -> set[str]:
    drifted = set()
    for line in spv_lines:
        parts = line.split(None, 1)
        if len(parts) == 2 and ":" in parts[1]:
            rel = parts[1].split(":", 1)[0].strip().replace("\\", "/")
            drifted.add(rel)
    return drifted


def check_consistency(
    root: Path,
    run_cargo=None,
    run_git=None,
    which_fn=None,
    verbose: bool = True,
) -> tuple[int, str, list[str], float]:
    spv_check = _load_spv_check()
    if spv_check is None:
        return 2, "repo_consistency: 没跑成 —— 无法加载 tools/spv_check.py", [], 0.0

    for req in (Path("Cargo.toml"), Path("build.rs"), spv_check.MANIFEST_REL):
        if not (root / req).is_file():
            return 2, f"repo_consistency: 没跑成 —— 缺少必需文件 {root / req}", [], 0.0

    if run_cargo is None:
        probe = which_fn or shutil.which
        if probe("cargo") is None:
            return 2, "repo_consistency: 没跑成 —— 未找到 cargo 命令", [], 0.0

    st_rc, before_status, st_err = _git_assets_status(root, run_git=run_git)
    if st_rc != 0:
        return st_rc, st_err, [], 0.0

    m_rc, expected_manifest, m_err = spv_check.load_manifest(root / spv_check.MANIFEST_REL)
    if m_rc != 0:
        return 2, m_err, [], 0.0

    before_hashes = {
        rel: spv_check.sha256_file(root / rel)
        for rel in spv_check.collect_spv_paths(root)
    }

    # 第 1 步：只推进 mtime（绝不删除 .spv），强制重跑 build.rs 的 SPIR-V 产出校验
    touched = _touch_build_inputs(root)
    t0 = time.monotonic()
    if run_cargo is not None:
        try:
            cargo_rc, cargo_out = run_cargo(root)
        except OSError as e:
            return 2, f"repo_consistency: 没跑成 —— 无法启动 cargo: {e}", [], 0.0
    else:
        try:
            proc = subprocess.run(
                ["cargo", "build", "--release"],
                cwd=str(root),
                capture_output=True,
                text=True,
                encoding="utf-8",
                errors="replace",
            )
            cargo_rc = proc.returncode
            cargo_out = (proc.stderr or "") + "\n" + (proc.stdout or "")
        except OSError as e:
            return 2, f"repo_consistency: 没跑成 —— 无法启动 cargo: {e}", [], 0.0
    elapsed = time.monotonic() - t0

    # 第 2 步：比对构建前后 git status --porcelain assets/ 与磁盘哈希
    st2_rc, after_status, st2_err = _git_assets_status(root, run_git=run_git)
    if st2_rc != 0:
        return st2_rc, st2_err, [], elapsed

    after_hashes = {
        rel: spv_check.sha256_file(root / rel)
        for rel in spv_check.collect_spv_paths(root)
    }

    changed_by_status = {
        p
        for p in set(before_status) | set(after_status)
        if p.endswith(".spv") and after_status.get(p) != before_status.get(p)
    }
    changed_by_hash = {
        p
        for p in set(before_hashes) | set(after_hashes)
        if after_hashes.get(p) != before_hashes.get(p)
    }
    build_changed = sorted(changed_by_status | changed_by_hash)

    # 第 3 步：调用 spv_check.py 复核磁盘与期望清单
    spv_rc, spv_msg, spv_lines = spv_check.check_manifest(root)
    if spv_rc == 2:
        return 2, spv_msg, [], elapsed

    drifted_paths = _parse_spv_drift_paths(spv_lines)
    affected = sorted(set(build_changed) | drifted_paths)

    details: list[str] = []
    inconsistent = False

    if cargo_rc != 0:
        inconsistent = True
        tail_lines = [ln.strip() for ln in cargo_out.splitlines() if ln.strip()][-6:]
        details.append(f"BUILD_FAIL cargo build --release rc={cargo_rc}: {' | '.join(tail_lines)}")

    build_assets_mutated = bool(build_changed)
    if build_assets_mutated:  # repo_consistency_assets_gate
        inconsistent = True

    if spv_rc == 1:
        inconsistent = True

    for rel in affected:
        src = SPV_SOURCES.get(rel, "build.rs / assets/rt")
        exp = expected_manifest.get(rel, before_hashes.get(rel, "<unlisted>"))
        act = after_hashes.get(rel, "<missing>")
        reasons = []
        if rel in build_changed:
            reasons.append("build_changed")
        if rel in drifted_paths:
            reasons.append("manifest_drift")
        details.append(f"{rel} <- {src} [{'+'.join(reasons) or 'mismatch'}]: expect={exp} actual={act}")

    if verbose:
        print(
            f"repo_consistency: Step1 touch {','.join(touched)} + cargo build --release "
            f"rc={cargo_rc} ({elapsed:.2f}s)"
        )
        print(
            f"repo_consistency: Step2 assets/ 状态变化: before={len(before_status)} 条 "
            f"after={len(after_status)} 条 build_changed={len(build_changed)}"
        )
        print(f"repo_consistency: Step3 {spv_msg}")

    if inconsistent:
        msg = (
            f"repo_consistency: 不自洽（build_changed={len(build_changed)}, "
            f"manifest_drift={len(drifted_paths)}, 耗时 {elapsed:.2f}s）"
        )
        return 1, msg, details, elapsed

    msg = (
        f"repo_consistency: OK（耗时 {elapsed:.2f}s，"
        f"构建前后 assets/ 一致，{len(after_hashes)} 个 .spv 匹配清单）"
    )
    return 0, msg, [], elapsed


def self_test() -> int:
    spv_check = _load_spv_check()
    if spv_check is None:
        print("SELF-TEST FAIL: 无法加载 tools/spv_check.py")
        return 2

    with tempfile.TemporaryDirectory(prefix="repo_consistency_selftest_") as td:
        root = Path(td)
        (root / "assets" / "rt").mkdir(parents=True)
        (root / "tools").mkdir()
        (root / "Cargo.toml").write_text('[package]\nname = "dummy"\nversion = "0.1.0"\n', encoding="utf-8")
        (root / "build.rs").write_text("fn main() {}\n", encoding="utf-8")
        shutil.copyfile(Path(__file__).resolve().parent / "spv_check.py", root / "tools" / "spv_check.py")

        sample_files = {
            "assets/triangle.frag.spv": b"\x03\x02\x23\x07frag-v1",
            "assets/mesh.spv": b"\x03\x02\x23\x07mesh-v1",
            "assets/rt/pt_panorama.spv": b"\x03\x02\x23\x07pt-v1",
        }
        for rel, data in sample_files.items():
            (root / rel).write_bytes(data)

        lines = [f"{spv_check.sha256_file(root / rel)}  {rel}" for rel in sorted(sample_files)]
        (root / "tools" / "spv_manifest.txt").write_text("\n".join(lines) + "\n", encoding="utf-8")

        # 设一个更早的 mtime，验证 Step 1 的 touch 会推新时间戳
        old_ts = time.time() - 120.0
        os.utime(root / "build.rs", (old_ts, old_ts))

        git_state = {"before": "", "after": ""}

        def fake_git(_r):
            key = "after" if fake_git.calls % 2 == 1 else "before"
            fake_git.calls += 1
            return 0, git_state[key], ""

        fake_git.calls = 0

        # 0) clean => rc=0
        rc0, msg0, det0, _ = check_consistency(
            root,
            run_cargo=lambda _r: (0, ""),
            run_git=fake_git,
            verbose=False,
        )
        assert rc0 == 0, f"expected 0 on clean, got {rc0}: {msg0} {det0}"
        assert (root / "build.rs").stat().st_mtime > old_ts + 30.0, "touch build.rs 必须推进 mtime"

        # 1a) 构建触发 assets/triangle.frag.spv 写盘变化且清单保持旧哈希 => rc=1 且点名文件与源
        fake_git.calls = 0
        git_state["before"] = ""
        git_state["after"] = " M assets/triangle.frag.spv\n"

        def mutate_frag(_r):
            (root / "assets" / "triangle.frag.spv").write_bytes(b"\x03\x02\x23\x07frag-v2")
            return 0, ""

        rc1a, msg1a, det1a, _ = check_consistency(
            root, run_cargo=mutate_frag, run_git=fake_git, verbose=False
        )
        assert rc1a == 1, f"expected 1 on build SPV change, got {rc1a}: {msg1a}"
        joined1a = "\n".join(det1a)
        assert "assets/triangle.frag.spv" in joined1a and "FRAGMENT_SHADER_WGSL" in joined1a, joined1a
        assert "expect=" in joined1a and "actual=" in joined1a, joined1a

        # 1b) 仅 build 改脏了 git status assets/（清单恰与新磁盘一致，单独考验 Step 2 门）=> rc=1
        lines_v2 = [
            f"{spv_check.sha256_file(root / rel)}  {rel}"
            for rel in sorted(sample_files)
        ]
        # 清单先同步成 mesh-v2 后的期望，让 spv_check 返回 0，仅 Step 2 抓到 dirty diff
        (root / "assets" / "triangle.frag.spv").write_bytes(sample_files["assets/triangle.frag.spv"])
        (root / "assets" / "mesh.spv").write_bytes(b"\x03\x02\x23\x07mesh-v2")
        lines_v2 = [f"{spv_check.sha256_file(root / rel)}  {rel}" for rel in sorted(sample_files)]
        (root / "tools" / "spv_manifest.txt").write_text("\n".join(lines_v2) + "\n", encoding="utf-8")
        (root / "assets" / "mesh.spv").write_bytes(sample_files["assets/mesh.spv"])
        # 把 manifest 先设成 mesh-v2，令 fake cargo 把磁盘写回 mesh-v2 并变脏 assets/，此时 spv_check=0，全靠 Step 2 拦住
        fake_git.calls = 0
        git_state["before"] = ""
        git_state["after"] = " M assets/mesh.spv\n"

        def mutate_mesh(_r):
            (root / "assets" / "mesh.spv").write_bytes(b"\x03\x02\x23\x07mesh-v2")
            return 0, ""

        rc1b, msg1b, det1b, _ = check_consistency(
            root, run_cargo=mutate_mesh, run_git=fake_git, verbose=False
        )
        assert rc1b == 1, f"expected 1 on assets dirty diff even when manifest synced, got {rc1b}: {msg1b}"
        assert any("assets/mesh.spv" in d and "MESH_SHADER_WGSL" in d for d in det1b), det1b

        # 2a) 缺少 cargo => rc=2
        rc2a, msg2a, _, _ = check_consistency(
            root,
            run_cargo=None,
            run_git=fake_git,
            which_fn=lambda _cmd: None,
            verbose=False,
        )
        assert rc2a == 2, f"expected 2 when cargo missing, got {rc2a}: {msg2a}"

        # 2b) 缺少 manifest => rc=2
        fake_git.calls = 0
        git_state["before"] = ""
        git_state["after"] = ""
        (root / "tools" / "spv_manifest.txt").unlink()
        rc2b, msg2b, _, _ = check_consistency(
            root, run_cargo=lambda _r: (0, ""), run_git=fake_git, verbose=False
        )
        assert rc2b == 2, f"expected 2 when manifest missing, got {rc2b}: {msg2b}"

    print("repo_consistency --self-test: OK (0 clean, 1 build_changed/drift, 2 missing cargo/manifest)")
    return 0


def main() -> int:
    if "--self-test" in sys.argv:
        return self_test()
    root_override = os.environ.get("REPO_CONSISTENCY_ROOT", "").strip()
    root = Path(root_override) if root_override else ROOT
    rc, msg, details, _ = check_consistency(root, verbose=True)
    print(msg)
    for line in details:
        print(f"  {line}")
    return rc


if __name__ == "__main__":
    sys.exit(main())
