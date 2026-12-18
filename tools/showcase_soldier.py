#!/usr/bin/env python3
"""showcase_soldier.py —— 士兵四态剧照（Idle / Patrol / Chase / Attack）与 2x2 拼图。

流程：
  1) 探针：`RV3D_NPC_CAM=0 RV3D_NPC_POS=1` 启动一次，从日志 `npc_cam: 目标 #N npc=(x,y,z)`
     取第 0 只 NPC 的出生坐标（默认地图是确定的，但不写死坐标）。
  2) 正式：固定机位站到该 NPC 正前方 2.2 m（yaw=180 朝 +Z），`RV3D_SKIN_POSE_T=0.25` 把
     动画相位钉死，`sim.pause` 冻结；依次 `npc.state 0 <State>` → `render.shot` → `npc.dump 1`。
  3) 校验：四态 clip 必须分别是 idle / walk / run / aim 且 fallback=false；四张图两两不同。
  4) 拼图：2x2（每格 640x360 + 英文标签），默认写 docs/showcase/soldier_states.png。

用法：python3 tools/showcase_soldier.py [--out PATH] [--keep]
退出码：0=通过 / 1=不通过 / 2=没跑成（缺二进制、依赖、连不上 AIPC、超时）。
"""
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BIN = os.path.join(ROOT, "target", "release", "steel-front")
SIZE = "640x360"
OUT_DEFAULT = os.path.join(ROOT, "docs", "showcase", "soldier_states.png")
STATES = [("Idle", "idle"), ("Patrol", "walk"), ("Chase", "run"), ("Attack", "aim")]


def skip(msg):
    print(f"SHOWCASE SKIP: {msg}")
    sys.exit(2)


def free_port():
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    port = s.getsockname()[1]
    s.close()
    return port


class Aipc:
    def __init__(self, port):
        self.sock = socket.create_connection(("127.0.0.1", port), timeout=5)
        self.r = self.sock.makefile("rb")
        hello = self.r.readline().decode(errors="replace").strip()
        if not hello.startswith("HELLO"):
            raise RuntimeError(f"AIPC 握手失败: {hello!r}")

    def cmd(self, name, timeout=8.0):
        self.sock.settimeout(timeout)
        self.sock.sendall(f"CMD {name}\n".encode())
        deadline = time.time() + timeout
        while time.time() < deadline:
            line = self.r.readline().decode(errors="replace").strip()
            if line.startswith("OK") or line.startswith("ERR"):
                return line
        raise RuntimeError(f"AIPC 无回执: {name}")

    def close(self):
        try:
            self.r.close()
            self.sock.close()
        except Exception:
            pass


def connect_retry(port, seconds=25.0):
    t0 = time.time()
    last = None
    while time.time() - t0 < seconds:
        try:
            return Aipc(port), None
        except Exception as e:
            last = e
            time.sleep(0.25)
    return None, last


def base_env():
    env = dict(os.environ)
    env.update(
        {
            "RV3D_GPU": "igpu",
            "RV3D_HEADLESS": "1",
            "RV3D_HEADLESS_SIZE": SIZE,
            "RV3D_NO_HUD": "1",
        }
    )
    return env


def probe_npc0(outdir):
    """取第 0 只 NPC 的出生坐标；返回 (x,y,z) 或 None。"""
    env = base_env()
    env.update({"RV3D_NPC_CAM": "0", "RV3D_NPC_POS": "1", "RV3D_EXIT_AFTER": "5"})
    log_path = os.path.join(outdir, "probe.log")
    log = open(log_path, "wb")
    proc = subprocess.Popen([BIN], cwd=ROOT, env=env, stdout=log, stderr=subprocess.STDOUT)
    pat = re.compile(
        r"npc_cam: 目标 #\d+ npc=\(([-0-9.]+),([-0-9.]+),([-0-9.]+)\)"
    )
    pos = None
    try:
        t0 = time.time()
        while time.time() - t0 < 20.0:
            if proc.poll() is not None:
                break
            try:
                txt = open(log_path, "rb").read().decode(errors="replace")
            except Exception:
                txt = ""
            m = pat.search(txt)
            if m:
                pos = tuple(float(m.group(i)) for i in (1, 2, 3))
                break
            time.sleep(0.15)
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except Exception:
            proc.kill()
        log.close()
    return pos


def wait_shot(path, timeout=8.0):
    from PIL import Image

    t0 = time.time()
    while time.time() - t0 < timeout:
        if os.path.exists(path):
            try:
                with Image.open(path) as im:
                    im.load()
                return True
            except Exception:
                pass
        time.sleep(0.06)
    return False


def parse_dump_row(d):
    m = re.search(r"state=(\w+) clip=(\S+) t=[0-9.]+ fallback=(\w+)", d)
    if not m:
        return None
    return m.group(1), m.group(2), m.group(3) == "true"


def main():
    keep = "--keep" in sys.argv
    out_path = OUT_DEFAULT
    if "--out" in sys.argv:
        out_path = os.path.abspath(sys.argv[sys.argv.index("--out") + 1])
    if not os.path.isfile(BIN):
        skip(f"缺少二进制 {BIN}（先 cargo build --release）")
    try:
        import numpy as np
        from PIL import Image, ImageDraw, ImageFont
    except Exception as e:
        skip(f"缺少 numpy/PIL: {e}")

    outdir = tempfile.mkdtemp(prefix="sf_show_")
    try:
        pos = probe_npc0(outdir)
        if pos is None:
            skip("探针未取到 NPC0 坐标（看 probe.log）")
        x, y, z = pos
        cam = f"fly:{x:.2f},{y + 1.25:.2f},{z - 2.2:.2f}:180,0"
        print(f"SHOWCASE npc0=({x:.2f},{y:.2f},{z:.2f}) cam={cam}")

        port = free_port()
        env = base_env()
        env.update(
            {
                "RV3D_AUTOSTART": "1",
                "RV3D_NO_NPC_CULL": "1",
                "RV3D_CAM": cam,
                "RV3D_SKIN_POSE_T": "0.25",
                "RV3D_AIPC": str(port),
            }
        )
        log = open(os.path.join(outdir, "showcase.log"), "wb")
        proc = subprocess.Popen([BIN], cwd=ROOT, env=env, stdout=log, stderr=subprocess.STDOUT)
        conn = None
        rows = []
        shots = []
        try:
            conn, err = connect_retry(port)
            if conn is None:
                skip(f"AIPC 连不上: {err}")
            t0 = time.time()
            while time.time() - t0 < 25.0:
                d = conn.cmd("npc.dump 1")
                if d.startswith("OK") and "npcs=0" not in d and "npcs=" in d:
                    break
                time.sleep(0.3)
            else:
                skip("NPC 未生成")
            if not conn.cmd("sim.pause").startswith("OK"):
                skip("sim.pause 失败")
            time.sleep(0.4)

            for state, expected in STATES:
                r = conn.cmd(f"npc.state 0 {state}")
                if not r.startswith("OK"):
                    print(f"SHOWCASE FAIL: npc.state {state}: {r}")
                    sys.exit(1)
                time.sleep(0.25)
                d = conn.cmd("npc.dump 1")
                row = parse_dump_row(d)
                if row is None:
                    print(f"SHOWCASE FAIL: npc.dump 解析失败: {d[:100]}")
                    sys.exit(1)
                got_state, clip, fallback = row
                ok = (got_state == state) and (clip == expected) and (not fallback)
                print(
                    f"  {state:6s} -> state={got_state} clip={clip} fallback={fallback} "
                    f"{'OK' if ok else 'MISMATCH(期望 ' + expected + ')'}"
                )
                rows.append((state, clip, fallback, ok))
                path = os.path.join(outdir, f"{state.lower()}.png")
                r = conn.cmd(f"render.shot {path}")
                if not r.startswith("OK") or not wait_shot(path):
                    skip(f"截图失败: {state}")
                shots.append(path)
        finally:
            if conn is not None:
                conn.close()
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except Exception:
                proc.kill()
            log.close()

        bad = [r for r in rows if not r[3]]
        if bad:
            print("SHOWCASE FAIL: 状态→clip 映射不符:", bad)
            sys.exit(1)

        imgs = []
        for p in shots:
            with Image.open(p) as im:
                imgs.append(im.convert("RGB").copy())
        w, h = imgs[0].size

        # 两两差异：四态姿态必须真的不同（同一相位 0.25s 下）
        def diff_px(a, b):
            return int((np.abs(a - b).max(axis=2) > 0).sum())

        worst = 0
        for i in range(len(imgs)):
            for j in range(i + 1, len(imgs)):
                a = np.asarray(imgs[i], dtype=np.int16)
                b = np.asarray(imgs[j], dtype=np.int16)
                n = diff_px(a, b)
                worst = max(worst, n)
                print(f"  diff {STATES[i][0]}-{STATES[j][0]}: {n} px")
                if n == 0:
                    print("SHOWCASE FAIL: 两种状态画面完全相同（pose 没换）")
                    sys.exit(1)

        # 2x2 拼图 + 英文标签（默认字体无 CJK 字形）
        label_h = 26
        sheet = Image.new("RGB", (w * 2, (h + label_h) * 2), (18, 18, 20))
        draw = ImageDraw.Draw(sheet)
        try:
            font = ImageFont.load_default(size=18)
        except Exception:
            font = ImageFont.load_default()
        for idx, (state, clip, _fb, _ok) in enumerate(rows):
            col, row_i = idx % 2, idx // 2
            ox, oy = col * w, row_i * (h + label_h)
            sheet.paste(imgs[idx], (ox, oy + label_h))
            draw.text((ox + 8, oy + 4), f"{state.upper()}   clip={clip}", fill=(235, 235, 220), font=font)
        os.makedirs(os.path.dirname(out_path), exist_ok=True)
        sheet.save(out_path, optimize=True)
        size = os.path.getsize(out_path)
        print(f"SHOWCASE OK: 4 states -> {out_path} ({w * 2}x{(h + label_h) * 2}, {size} B)")
        sys.exit(0)
    finally:
        if keep:
            print(f"SHOWCASE keep: {outdir}")
        else:
            shutil.rmtree(outdir, ignore_errors=True)


if __name__ == "__main__":
    main()
