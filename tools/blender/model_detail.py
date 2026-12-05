"""Blender 建模改件：给已入库 GLB 加"真几何"细节（不是重写程序化生成器）。

流程（按 blender-modeling 技能）：import GLB → 建模操作 → 导出同样的 GLB 约定。
本轮加的是 **Bevel 修改器**（真实倒角）：让墙板/窗洞/檐口的棱线在引擎里
有可读的高光与轮廓，而不是靠顶点色假装。

用法：
  blender --background --python tools/blender/model_detail.py -- <in.glb> <out.glb> [width] [segments]
"""
import sys, os, math
import bpy

def main():
    argv = sys.argv[sys.argv.index("--") + 1:]
    src, out = argv[0], argv[1]
    width = float(argv[2]) if len(argv) > 2 else 0.025
    segs = int(argv[3]) if len(argv) > 3 else 2

    bpy.ops.wm.read_factory_settings(use_empty=True)
    bpy.ops.import_scene.gltf(filepath=src)
    obs = [o for o in bpy.context.scene.objects if o.type == "MESH"]
    assert len(obs) == 1, f"期望单 mesh，实际 {len(obs)}"
    ob = obs[0]
    me = ob.data
    v0, f0 = len(me.vertices), len(me.polygons)
    ca_names = [a.name for a in me.color_attributes]
    # 引擎的导出约定是 "Col"
    for a in list(me.color_attributes):
        if a.name != "Col":
            a.name = "Col"
    # 尺寸契约：不动变换、不动顶点坐标（倒角只切棱）
    minv = [min(v.co[i] for v in me.vertices) for i in range(3)]
    maxv = [max(v.co[i] for v in me.vertices) for i in range(3)]

    # ---- 真实构件：楼板缝凹槽（内切 4.5 cm，走 Boolean；不改变包围盒） ----
    # 契约尺寸已把 7 cm 勒脚算进去 ⇒ 任何"外挑"都会破坏 footprint。凹槽是唯一合规的
    # 真实几何：远看是楼板分缝的阴影线，近看有真实深度与自遮挡。
    me = ob.data
    ca = me.color_attributes[0] if len(me.color_attributes) else None
    def _lum(c):
        return 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
    def _face_col(poly):
        if ca is None:
            return (0.5, 0.5, 0.5)
        cs = [tuple(ca.data[li].color)[:3] for li in poly.loop_indices]
        n = max(1, len(cs))
        return tuple(sum(c[i] for c in cs) / n for i in range(3))
    xs = [v.co.x for v in me.vertices]; ys = [v.co.y for v in me.vertices]; zs = [v.co.z for v in me.vertices]
    x0, x1, y0, y1, z0, z1 = min(xs), max(xs), min(ys), max(ys), min(zs), max(zs)
    rows = set()
    for poly in me.polygons:
        if abs(poly.normal.z) > 0.25 or poly.area < 0.9 or poly.area > 3.0:
            continue
        if _lum(_face_col(poly)) > 0.20:
            continue
        rows.add(round(min(me.vertices[vi].co.z for vi in poly.vertices), 2))
    GROOVE_D = 0.045
    GROOVE_H = 0.13
    cutters = []
    def _cutter(center, size):
        bpy.ops.mesh.primitive_cube_add(size=1.0, location=center)
        c = bpy.context.active_object
        c.scale = (size[0], size[1], size[2])
        bpy.ops.object.transform_apply(location=False, rotation=False, scale=True)
        cutters.append(c)
        return c
    for rz in sorted(rows):
        if rz <= z0 + 0.4 or rz >= z1 - 0.5:
            continue
        cz = rz - GROOVE_H * 0.5
        for sx, x in ((1.0, x1), (-1.0, x0)):
            _cutter((x - sx * (GROOVE_D - 0.005) * 0.5, (y0 + y1) * 0.5, cz),
                    (GROOVE_D, (y1 - y0) + 0.2, GROOVE_H))
        for sy, y in ((1.0, y1), (-1.0, y0)):
            _cutter(((x0 + x1) * 0.5, y - sy * (GROOVE_D - 0.005) * 0.5, cz),
                    ((x1 - x0) + 0.2, GROOVE_D, GROOVE_H))
    if cutters:
        bpy.ops.object.select_all(action="DESELECT")
        for c in cutters:
            c.select_set(True)
        bpy.context.view_layer.objects.active = cutters[0]
        bpy.ops.object.join()
        cutter = bpy.context.active_object
        boolean = ob.modifiers.new("Boolean", "BOOLEAN")
        boolean.operation = "DIFFERENCE"
        boolean.solver = "EXACT"
        boolean.object = cutter
        bpy.context.view_layer.objects.active = ob
        bpy.ops.object.modifier_apply(modifier=boolean.name)
        bpy.data.objects.remove(cutter, do_unlink=True)
        me = ob.data

    bpy.context.view_layer.objects.active = ob
    ob.select_set(True)
    mod = ob.modifiers.new("Bevel", "BEVEL")
    mod.width = width
    mod.segments = segs
    mod.limit_method = "ANGLE"
    mod.angle_limit = math.radians(30.0)
    mod.use_clamp_overlap = True
    bpy.ops.object.modifier_apply(modifier=mod.name)

    minv2 = [min(v.co[i] for v in me.vertices) for i in range(3)]
    maxv2 = [max(v.co[i] for v in me.vertices) for i in range(3)]
    bpy.ops.export_scene.gltf(
        filepath=out, export_format="GLB", use_selection=True, export_yup=True,
        export_apply=True, export_normals=True, export_texcoords=True,
        export_vertex_color="NAME", export_vertex_color_name="Col",
        export_materials="NONE", export_extras=False, export_animations=False,
        export_morph=False, export_skins=False,
    )
    print(f"DETAIL src={os.path.basename(src)} verts {v0}->{len(me.vertices)} "
          f"faces {f0}->{len(me.polygons)} colors={ca_names}->{[a.name for a in me.color_attributes]}")
    print(f"DETAIL bbox {minv}..{maxv} -> {minv2}..{maxv2}")

main()
