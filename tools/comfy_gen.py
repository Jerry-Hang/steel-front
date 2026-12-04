#!/usr/bin/env python3
"""本地 ComfyUI + qwen-image-2.1-turbo-Q4_K_M（8 步）出图脚本。

用法：
    python3 tools/comfy_gen.py <前缀> <宽> <高> "<提示词>" [seed] [steps]
输出：打印生成文件的绝对路径（在 ComfyUI 的 output 目录）。

前置：ComfyUI 在 127.0.0.1:8189 运行（桌面「ComfyUI 图像生成」或
`~/ai/ComfyUI/venv/bin/python main.py --port 8189`）。
详见 docs/GENERATED-TEXTURES.md。
"""
import json
import sys
import time
import urllib.request
import pathlib

HOST = "http://127.0.0.1:8189"
MODEL = "qwen-image-2.1-turbo-Q4_K_M.gguf"
CLIP = "qwen3vl_8b_int8_convrot.safetensors"
VAE = "qwen_image_2.1_vae_bf16.safetensors"
OUT = pathlib.Path.home() / "ai" / "ComfyUI" / "output"


def _req(path, payload=None):
    if payload is None:
        return json.loads(urllib.request.urlopen(HOST + path, timeout=60).read())
    r = urllib.request.Request(
        HOST + path,
        data=json.dumps(payload).encode(),
        headers={"Content-Type": "application/json"},
    )
    return json.loads(urllib.request.urlopen(r, timeout=60).read())


def build(prefix, w, h, prompt, seed, steps, negative=""):
    return {
        "451": {"class_type": "UnetLoaderGGUF", "inputs": {"unet_name": MODEL}},
        "453": {"class_type": "CLIPLoader", "inputs": {"clip_name": CLIP, "type": "qwen_image"}},
        "454": {"class_type": "VAELoader", "inputs": {"vae_name": VAE}},
        "456": {"class_type": "EmptyLatentImage",
                "inputs": {"width": w, "height": h, "batch_size": 1}},
        "452": {"class_type": "TextEncodeQwenImage21",
                "inputs": {"clip": ["453", 0], "prompt": prompt,
                           "negative_prompt": negative, "resolution": 1024}},
        "458": {"class_type": "KSampler",
                "inputs": {"model": ["451", 0], "seed": seed, "steps": steps, "cfg": 1.0,
                           "sampler_name": "euler", "scheduler": "simple",
                           "positive": ["452", 0], "negative": ["452", 1],
                           "latent_image": ["456", 0], "denoise": 1.0}},
        "457": {"class_type": "VAEDecode", "inputs": {"samples": ["458", 0], "vae": ["454", 0]}},
        "461": {"class_type": "SaveImage",
                "inputs": {"images": ["457", 0], "filename_prefix": prefix}},
    }


def main():
    if len(sys.argv) < 5:
        print(__doc__)
        return 2
    prefix, w, h, prompt = sys.argv[1], int(sys.argv[2]), int(sys.argv[3]), sys.argv[4]
    seed = int(sys.argv[5]) if len(sys.argv) > 5 else 1
    steps = int(sys.argv[6]) if len(sys.argv) > 6 else 8
    pid = _req("/prompt", {"prompt": build(prefix, w, h, prompt, seed, steps)})["prompt_id"]
    t0 = time.time()
    while time.time() - t0 < 2400:
        time.sleep(3)
        hist = _req(f"/history/{pid}")
        if pid in hist:
            st = hist[pid].get("status", {})
            if st.get("status_str") == "error":
                print(json.dumps(st, ensure_ascii=False)[:600], file=sys.stderr)
                return 1
            for node in hist[pid].get("outputs", {}).values():
                for img in node.get("images", []):
                    print(str(OUT / img.get("subfolder", "") / img["filename"]))
                    return 0
    print("超时", file=sys.stderr)
    return 1


if __name__ == "__main__":
    sys.exit(main())
