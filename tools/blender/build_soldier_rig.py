"""Procedural rigged soldier generator v2 — real Blender modeling (bmesh primitives, bevels, smooth shading).

Usage (headless only):
  blender --background --python tools/blender/build_soldier_rig.py -- [out_dir] [name]
Defaults:
  out_dir = assets/soldier
  name    = soldier_rig

v1 (2026-12-18 batch 16/17) hand-placed quads with flat shading; in the engine it read as a stack
of crossed 2D cards.  v2 builds the figure from **bmesh primitives** (uv-spheres, cones/cylinders,
beveled cubes) with smooth normals, so every limb/torso is a real closed volume:
  - 1.84 m tall, origin at bottom center (z=0 ground, +Y forward, Blender +Z up -> glTF +Y up).
  - Single mesh, single primitive, vertex color layer "Col" (AO-ish gradient), normals, zero UVs.
  - 7 bones: hips, torso, head, arm_l, arm_r, leg_l, leg_r; every part 100% weighted to one bone.
  - 4 cyclic NLA clips @30fps LINEAR:
      idle (1.000s), walk (1.000s), run (0.600s), aim (0.800s)

Budget: engine caps are SOLDIER_MESH_VERTS=4096 / SOLDIER_MESH_INDICES=8192 (~2730 tris).
"""

import math
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import bmesh  # noqa: E402
import bpy  # noqa: E402
from mathutils import Euler, Matrix, Vector  # noqa: E402

REPO_ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
DEFAULT_OUT_DIR = os.path.join(REPO_ROOT, "assets", "soldier")
FPS = 30

BONE_SPECS = [
    ("hips", None, (0.0, 0.0, 0.92), (0.0, 0.0, 1.08)),
    ("torso", "hips", (0.0, 0.0, 1.05), (0.0, 0.0, 1.25)),
    ("head", "torso", (0.0, 0.0, 1.50), (0.0, 0.0, 1.68)),
    ("arm_l", "torso", (-0.235, 0.0, 1.44), (-0.235, 0.0, 1.60)),
    ("arm_r", "torso", (0.235, 0.0, 1.44), (0.235, 0.0, 1.60)),
    ("leg_l", "hips", (-0.105, 0.0, 0.92), (-0.105, 0.0, 1.08)),
    ("leg_r", "hips", (0.105, 0.0, 0.92), (0.105, 0.0, 1.08)),
]

# Linear RGB, same hue family as build_soldier.py but lifted one notch (batch 17 readability pass).
PALETTE = {
    "fatigue": (0.304, 0.318, 0.226),
    "fatigue_dark": (0.233, 0.248, 0.175),
    "armour": (0.178, 0.196, 0.149),
    "armour_light": (0.227, 0.246, 0.187),
    "boot": (0.065, 0.062, 0.059),
    "skin": (0.422, 0.319, 0.248),
    "helmet": (0.198, 0.211, 0.174),
    "webbing": (0.255, 0.240, 0.198),
    "gunmetal": (0.098, 0.101, 0.106),
    "wood": (0.210, 0.151, 0.092),
}

_PARTS = []


# --------------------------------------------------------------------------------------------
# bmesh primitives -> object (with Col attribute + single vertex group)
# --------------------------------------------------------------------------------------------
def _finish(name, bm, color, bone):
    bmesh.ops.recalc_face_normals(bm, faces=list(bm.faces))
    me = bpy.data.meshes.new(name)
    bm.to_mesh(me)
    bm.free()
    ob = bpy.data.objects.new(name, me)
    bpy.context.collection.objects.link(ob)

    ca = me.color_attributes.new(name="Col", type="BYTE_COLOR", domain="POINT")
    n = len(me.vertices)
    for i, v in enumerate(me.vertices):
        # gentle height AO: feet 0.80 -> top 1.00
        k = 0.80 + 0.20 * min(1.0, max(0.0, v.co.z / 1.80))
        ca.data[i].color = (color[0] * k, color[1] * k, color[2] * k, 1.0)

    for p in me.polygons:
        p.use_smooth = True

    vg = ob.vertex_groups.new(name=bone)
    vg.add(list(range(n)), 1.0, "REPLACE")
    _PARTS.append(ob)
    return ob


def _xform(bm, loc, rot, scale):
    m = (
        Matrix.Translation(Vector(loc))
        @ Euler(rot, "XYZ").to_matrix().to_4x4()
        @ Matrix.Diagonal((scale[0], scale[1], scale[2], 1.0))
    )
    bmesh.ops.transform(bm, matrix=m, verts=list(bm.verts))


def box(name, center, size, color, bone, rot=(0.0, 0.0, 0.0), bevel=0.02, segs=1):
    """Beveled cube (closed volume, smooth normals after the bevel)."""
    bm = bmesh.new()
    bmesh.ops.create_cube(bm, size=1.0)
    _xform(bm, center, rot, size)
    if bevel > 0.0:
        bmesh.ops.bevel(
            bm,
            geom=list(bm.edges) + list(bm.verts),
            offset=bevel,
            segments=segs,
            affect="EDGES",
            clamp_overlap=True,
            profile=0.5,
        )
    return _finish(name, bm, color, bone)


def ball(name, center, radius, color, bone, scale=(1.0, 1.0, 1.0), rot=(0.0, 0.0, 0.0), u=8, v=4):
    """UV sphere (bmesh.ops.create_uvsphere) — real round volume."""
    bm = bmesh.new()
    bmesh.ops.create_uvsphere(bm, u_segments=u, v_segments=v, radius=1.0)
    _xform(bm, center, rot, (radius * scale[0], radius * scale[1], radius * scale[2]))
    return _finish(name, bm, color, bone)


def tube(name, p0, p1, r0, r1, color, bone, segs=8, cap=True):
    """Cone/cylinder between two points (bmesh.ops.create_cone)."""
    p0 = Vector(p0)
    p1 = Vector(p1)
    d = p1 - p0
    length = d.length
    bm = bmesh.new()
    bmesh.ops.create_cone(
        bm,
        cap_ends=cap,
        cap_tris=True,
        segments=segs,
        radius1=r0,
        radius2=r1,
        depth=length,
    )
    q = Vector((0.0, 0.0, 1.0)).rotation_difference(d.normalized())
    m = Matrix.Translation((p0 + p1) * 0.5) @ q.to_matrix().to_4x4()
    bmesh.ops.transform(bm, matrix=m, verts=list(bm.verts))
    return _finish(name, bm, color, bone)


# --------------------------------------------------------------------------------------------
# Character
# --------------------------------------------------------------------------------------------
def build_soldier():
    P = PALETTE
    U8 = dict(u=8, v=4)      # 48 tris: joints
    U12 = dict(u=12, v=6)    # 120 tris: head / helmet (v=8 会超 SOLDIER_MESH_INDICES)

    # ---- hips ----
    box("pelvis", (0.0, 0.0, 1.00), (0.32, 0.22, 0.16), P["fatigue_dark"], "hips", bevel=0.045, segs=2)
    box("belt", (0.0, 0.0, 1.085), (0.335, 0.235, 0.05), P["webbing"], "hips", bevel=0.012)
    box("buckle", (0.0, 0.125, 1.085), (0.06, 0.02, 0.045), P["gunmetal"], "hips", bevel=0.006)

    # ---- torso / vest / pack ----
    box("torso", (0.0, 0.0, 1.27), (0.38, 0.24, 0.36), P["fatigue"], "torso", bevel=0.055, segs=2)
    box("vest", (0.0, 0.012, 1.335), (0.43, 0.30, 0.27), P["armour"], "torso", bevel=0.05, segs=2)
    box("plate", (0.0, 0.165, 1.36), (0.24, 0.035, 0.18), P["armour_light"], "torso", bevel=0.012)
    box("belly", (0.0, 0.005, 1.11), (0.33, 0.26, 0.12), P["fatigue_dark"], "torso", bevel=0.03)
    for i, dx in enumerate((-0.125, 0.0, 0.125)):
        box(f"pouch{i}", (dx, 0.185, 1.16), (0.10, 0.055, 0.115), P["webbing"], "torso", bevel=0.018)
    box("backpack", (0.0, -0.185, 1.30), (0.30, 0.15, 0.32), P["armour"], "torso", bevel=0.045, segs=2)
    tube("bedroll", (-0.15, -0.19, 1.485), (0.15, -0.19, 1.485), 0.05, 0.05, P["webbing"], "torso", segs=8)
    for side in (-1.0, 1.0):
        ball(
            f"shoulder_pad{side}", (side * 0.205, 0.0, 1.47), 0.085, P["armour_light"], "torso",
            scale=(1.05, 1.0, 0.85), **U8,
        )

    # ---- head ----
    tube("neck", (0.0, 0.0, 1.45), (0.0, 0.005, 1.57), 0.052, 0.048, P["skin"], "head", segs=8)
    ball("head", (0.0, 0.01, 1.65), 0.10, P["skin"], "head", scale=(0.93, 1.0, 1.12), **U12)
    ball("helmet", (0.0, 0.0, 1.705), 0.125, P["helmet"], "head", scale=(1.0, 1.06, 0.90), **U12)
    box("goggles", (0.0, 0.098, 1.675), (0.16, 0.035, 0.038), P["gunmetal"], "head", bevel=0.008)
    box("helmet_band", (0.0, 0.0, 1.745), (0.24, 0.25, 0.022), P["webbing"], "head", bevel=0.006)

    # ---- arms (each part on its own bone; rigid weights) ----
    for side, bone, sign in ((-1.0, "arm_l", -1.0), (1.0, "arm_r", 1.0)):
        sx = sign
        shoulder = (sx * 0.225, 0.0, 1.43)
        elbow = (sx * 0.255, 0.03, 1.18)
        if sign < 0:
            wrist = (sx * 0.25, 0.10, 0.955)   # left arm hangs
        else:
            wrist = (sx * 0.25, 0.15, 1.00)    # right hand carries the rifle
        ball(f"shoulder_j{sign}", shoulder, 0.062, P["fatigue"], bone, **U8)
        tube(f"upper_arm{sign}", shoulder, elbow, 0.060, 0.050, P["fatigue"], bone, segs=8)
        ball(f"elbow{sign}", elbow, 0.052, P["fatigue"], bone, **U8)
        tube(f"forearm{sign}", elbow, wrist, 0.050, 0.042, P["fatigue"], bone, segs=8)
        hc = (wrist[0], wrist[1] + 0.02, wrist[2] - 0.035)
        box(f"hand{sign}", hc, (0.07, 0.11, 0.09), P["boot"], bone, bevel=0.022, segs=2)

    # ---- rifle (on arm_r, held at the right hand) ----
    rx, ry, rz = 0.25, 0.15, 1.00
    box("rifle_receiver", (rx, ry + 0.09, rz + 0.02), (0.055, 0.40, 0.085), P["gunmetal"], "arm_r", bevel=0.010)
    box("rifle_handguard", (rx, ry + 0.325, rz + 0.022), (0.050, 0.20, 0.070), P["wood"], "arm_r", bevel=0.010)
    tube("rifle_barrel", (rx, ry + 0.425, rz + 0.025), (rx, ry + 0.55, rz + 0.025), 0.013, 0.013, P["gunmetal"], "arm_r", segs=8)
    tube("rifle_muzzle", (rx, ry + 0.55, rz + 0.025), (rx, ry + 0.595, rz + 0.025), 0.019, 0.019, P["gunmetal"], "arm_r", segs=8)
    box("rifle_mag", (rx, ry + 0.10, rz - 0.065), (0.04, 0.09, 0.15), P["gunmetal"], "arm_r", bevel=0.008)
    box("rifle_stock", (rx, ry - 0.135, rz + 0.015), (0.045, 0.20, 0.105), P["wood"], "arm_r", bevel=0.012)
    box("rifle_grip", (rx, ry - 0.02, rz - 0.045), (0.04, 0.055, 0.10), P["gunmetal"], "arm_r", bevel=0.008)

    # ---- legs ----
    for side, bone in ((-1.0, "leg_l"), (1.0, "leg_r")):
        sx = side
        hip = (sx * 0.105, 0.0, 0.925)
        knee = (sx * 0.11, 0.02, 0.52)
        ankle = (sx * 0.11, 0.0, 0.11)
        ball(f"hipj{sign_of(side)}", hip, 0.085, P["fatigue"], bone, scale=(1.0, 1.0, 0.9), **U8)
        tube(f"thigh{sign_of(side)}", (sx * 0.105, 0.0, 0.92), knee, 0.090, 0.072, P["fatigue"], bone, segs=8)
        ball(f"knee{sign_of(side)}", knee, 0.072, P["fatigue"], bone, **U8)
        box(f"kneepad{sign_of(side)}", (sx * 0.11, 0.075, 0.52), (0.10, 0.05, 0.11), P["armour"], bone, bevel=0.02)
        tube(f"shin{sign_of(side)}", (sx * 0.11, 0.01, 0.50), ankle, 0.070, 0.055, P["fatigue"], bone, segs=8)
        box(f"boot{sign_of(side)}", (sx * 0.11, 0.045, 0.06), (0.12, 0.27, 0.12), P["boot"], bone, bevel=0.035)


def sign_of(v):
    return "l" if v < 0 else "r"


def build_armature():
    arm_data = bpy.data.armatures.new("soldier_armature")
    arm = bpy.data.objects.new("soldier_armature", arm_data)
    bpy.context.collection.objects.link(arm)
    bpy.context.view_layer.objects.active = arm
    bpy.ops.object.mode_set(mode="EDIT")
    created = {}
    for bname, parent_name, head, tail in BONE_SPECS:
        eb = arm_data.edit_bones.new(bname)
        eb.head = head
        eb.tail = tail
        eb.roll = 0.0
        eb.use_connect = False
        if parent_name is not None:
            eb.parent = created[parent_name]
        created[bname] = eb
    bpy.ops.object.mode_set(mode="OBJECT")
    arm.location = (0.0, 0.0, 0.0)
    arm.rotation_euler = (0.0, 0.0, 0.0)
    arm.scale = (1.0, 1.0, 1.0)
    return arm


def join_parts(name, arm):
    bpy.ops.object.select_all(action="DESELECT")
    for ob in _PARTS:
        ob.select_set(True)
    bpy.context.view_layer.objects.active = _PARTS[0]
    bpy.ops.object.join()
    ob = bpy.context.view_layer.objects.active
    ob.name = name
    ob.data.name = name
    if not ob.data.uv_layers:
        uv = ob.data.uv_layers.new(name="UVMap")
    else:
        uv = ob.data.uv_layers.active
    # 🔴 新建的 UV 层内容是**未初始化**的（不是 0）——不清零的话 glTF 导出器会把每个角点按 UV
    #    拆成独立顶点（实测 1544 → 4542，超过 SOLDIER_MESH_VERTS=4096）。全 0 后 1544 保留。
    for d in uv.data:
        d.uv = (0.0, 0.0)
    ob.parent = arm
    mod = ob.modifiers.new("Armature", "ARMATURE")
    mod.object = arm
    return ob


# --------------------------------------------------------------------------------------------
# Animation helpers (unchanged from v1)
# --------------------------------------------------------------------------------------------
def world_rot_to_bone_quat(arm, bone_name, rx=0.0, ry=0.0, rz=0.0):
    """Express an armature-space XYZ rotation cleanly inside `bone_name`'s local axes."""
    wrot = Euler((rx, ry, rz), "XYZ").to_matrix()
    bmat = arm.data.bones[bone_name].matrix_local.to_3x3()
    lmat = bmat.transposed() @ wrot @ bmat
    return lmat.to_quaternion()


def set_linear_fcurves(action):
    fcurves = []
    if hasattr(action, "fcurves"):
        fcurves = list(action.fcurves)
    else:
        for slot in getattr(action, "slots", []):
            layer = action.layers[0] if getattr(action, "layers", None) else None
            if layer is None:
                continue
            for strip in layer.strips:
                bag = strip.channelbag(slot)
                if bag is not None:
                    fcurves.extend(bag.fcurves)
    for fc in fcurves:
        for kp in fc.keyframe_points:
            kp.interpolation = "LINEAR"
    return len(fcurves)


def clear_pose(arm):
    for pb in arm.pose.bones:
        pb.rotation_mode = "QUATERNION"
        pb.rotation_quaternion = (1.0, 0.0, 0.0, 0.0)
        pb.location = (0.0, 0.0, 0.0)
        pb.scale = (1.0, 1.0, 1.0)


def world_loc_to_bone_loc(arm, bone_name, dx=0.0, dy=0.0, dz=0.0):
    bmat = arm.data.bones[bone_name].matrix_local.to_3x3()
    v = bmat.transposed() @ Vector((dx, dy, dz))
    return (v.x, v.y, v.z)


def add_nla_clip(arm, clip_name, frames, pose_fn):
    bpy.context.view_layer.objects.active = arm
    bpy.ops.object.mode_set(mode="POSE")
    if arm.animation_data is None:
        arm.animation_data_create()
    action = bpy.data.actions.new(name=clip_name)
    arm.animation_data.action = action
    clear_pose(arm)

    total = frames[-1]
    for f in frames:
        phase = 2.0 * math.pi * (f / float(total))
        pose_fn(arm, phase, f)

    ncurves = set_linear_fcurves(action)
    track = arm.animation_data.nla_tracks.new()
    track.name = clip_name
    strip = track.strips.new(clip_name, 0, action)
    strip.name = clip_name
    strip.frame_start = 0
    strip.frame_end = total
    arm.animation_data.action = None
    clear_pose(arm)
    bpy.ops.object.mode_set(mode="OBJECT")
    return total / float(FPS), ncurves


def key_pose_idle(arm, phase, frame):
    pb_hips = arm.pose.bones["hips"]
    pb_hips.location = world_loc_to_bone_loc(
        arm, "hips", dx=0.008 * math.sin(phase), dz=0.008 * (1.0 - math.cos(phase))
    )
    pb_hips.rotation_quaternion = world_rot_to_bone_quat(arm, "hips", rz=math.radians(1.5 * math.sin(phase)))
    pb_hips.keyframe_insert("location", frame=frame)
    pb_hips.keyframe_insert("rotation_quaternion", frame=frame)

    pb_torso = arm.pose.bones["torso"]
    pb_torso.rotation_quaternion = world_rot_to_bone_quat(
        arm, "torso", rx=math.radians(2.2 * (0.5 - 0.5 * math.cos(phase)))
    )
    pb_torso.keyframe_insert("rotation_quaternion", frame=frame)

    pb_head = arm.pose.bones["head"]
    pb_head.rotation_quaternion = world_rot_to_bone_quat(
        arm, "head", rz=math.radians(5.0 * math.sin(phase))
    )
    pb_head.keyframe_insert("rotation_quaternion", frame=frame)

    for bname, sign in (("arm_l", 1.0), ("arm_r", -1.0)):
        pb = arm.pose.bones[bname]
        pb.rotation_quaternion = world_rot_to_bone_quat(
            arm, bname, rx=math.radians(2.5 * sign * math.sin(phase))
        )
        pb.keyframe_insert("rotation_quaternion", frame=frame)


def key_pose_walk(arm, phase, frame):
    c = math.cos(phase)
    s = math.sin(phase)

    pb_hips = arm.pose.bones["hips"]
    pb_hips.location = world_loc_to_bone_loc(
        arm, "hips", dz=0.025 * (0.5 - 0.5 * math.cos(2.0 * phase))
    )
    pb_hips.rotation_quaternion = world_rot_to_bone_quat(
        arm, "hips", rz=math.radians(5.0 * c)
    )
    pb_hips.keyframe_insert("location", frame=frame)
    pb_hips.keyframe_insert("rotation_quaternion", frame=frame)

    pb_torso = arm.pose.bones["torso"]
    pb_torso.rotation_quaternion = world_rot_to_bone_quat(
        arm, "torso", rx=math.radians(4.0), rz=math.radians(-7.0 * c)
    )
    pb_torso.keyframe_insert("rotation_quaternion", frame=frame)

    pb_head = arm.pose.bones["head"]
    pb_head.rotation_quaternion = world_rot_to_bone_quat(
        arm, "head", rx=math.radians(-3.0), rz=math.radians(3.0 * c)
    )
    pb_head.keyframe_insert("rotation_quaternion", frame=frame)

    # Opposite leg swing: cos(phase)=+1 at t=0 -> leg_l forward (+32 deg), leg_r back (-32 deg);
    # cos(pi)=-1 at t=0.5 -> leg_l back (-32 deg), leg_r forward (+32 deg).
    pb_leg_l = arm.pose.bones["leg_l"]
    pb_leg_l.rotation_quaternion = world_rot_to_bone_quat(arm, "leg_l", rx=math.radians(32.0 * c))
    pb_leg_l.keyframe_insert("rotation_quaternion", frame=frame)

    pb_leg_r = arm.pose.bones["leg_r"]
    pb_leg_r.rotation_quaternion = world_rot_to_bone_quat(arm, "leg_r", rx=math.radians(-32.0 * c))
    pb_leg_r.keyframe_insert("rotation_quaternion", frame=frame)

    # Opposing arms: right arm swings with left leg (+X rotation swings arm forward).
    pb_arm_l = arm.pose.bones["arm_l"]
    pb_arm_l.rotation_quaternion = world_rot_to_bone_quat(
        arm, "arm_l", rx=math.radians(-26.0 * c + 2.0 * s)
    )
    pb_arm_l.keyframe_insert("rotation_quaternion", frame=frame)

    pb_arm_r = arm.pose.bones["arm_r"]
    pb_arm_r.rotation_quaternion = world_rot_to_bone_quat(
        arm, "arm_r", rx=math.radians(18.0 * c)
    )
    pb_arm_r.keyframe_insert("rotation_quaternion", frame=frame)


def key_pose_run(arm, phase, frame):
    """0.6 s run cycle: bigger stride than walk, forward torso lean, hard arm pump."""
    c = math.cos(phase)
    s = math.sin(phase)

    pb_hips = arm.pose.bones["hips"]
    pb_hips.location = world_loc_to_bone_loc(
        arm, "hips", dz=0.055 * (0.5 - 0.5 * math.cos(2.0 * phase))
    )
    pb_hips.rotation_quaternion = world_rot_to_bone_quat(
        arm, "hips", rz=math.radians(7.0 * c), rx=math.radians(4.0)
    )
    pb_hips.keyframe_insert("location", frame=frame)
    pb_hips.keyframe_insert("rotation_quaternion", frame=frame)

    pb_torso = arm.pose.bones["torso"]
    pb_torso.rotation_quaternion = world_rot_to_bone_quat(
        arm, "torso", rx=math.radians(13.0), rz=math.radians(-10.0 * c)
    )
    pb_torso.keyframe_insert("rotation_quaternion", frame=frame)

    pb_head = arm.pose.bones["head"]
    pb_head.rotation_quaternion = world_rot_to_bone_quat(
        arm, "head", rx=math.radians(-8.0), rz=math.radians(4.0 * c)
    )
    pb_head.keyframe_insert("rotation_quaternion", frame=frame)

    pb_leg_l = arm.pose.bones["leg_l"]
    pb_leg_l.rotation_quaternion = world_rot_to_bone_quat(arm, "leg_l", rx=math.radians(50.0 * c))
    pb_leg_l.keyframe_insert("rotation_quaternion", frame=frame)

    pb_leg_r = arm.pose.bones["leg_r"]
    pb_leg_r.rotation_quaternion = world_rot_to_bone_quat(arm, "leg_r", rx=math.radians(-50.0 * c))
    pb_leg_r.keyframe_insert("rotation_quaternion", frame=frame)

    pb_arm_l = arm.pose.bones["arm_l"]
    pb_arm_l.rotation_quaternion = world_rot_to_bone_quat(
        arm, "arm_l", rx=math.radians(-42.0 * c + 3.0 * s)
    )
    pb_arm_l.keyframe_insert("rotation_quaternion", frame=frame)

    pb_arm_r = arm.pose.bones["arm_r"]
    pb_arm_r.rotation_quaternion = world_rot_to_bone_quat(
        arm, "arm_r", rx=math.radians(30.0 * c)
    )
    pb_arm_r.keyframe_insert("rotation_quaternion", frame=frame)


def key_pose_aim(arm, phase, frame):
    sway = math.sin(phase)
    breath = math.cos(phase)

    pb_hips = arm.pose.bones["hips"]
    pb_hips.rotation_quaternion = world_rot_to_bone_quat(arm, "hips", rz=math.radians(-10.0))
    pb_hips.keyframe_insert("rotation_quaternion", frame=frame)

    pb_torso = arm.pose.bones["torso"]
    pb_torso.rotation_quaternion = world_rot_to_bone_quat(
        arm,
        "torso",
        rx=math.radians(5.0 + 1.5 * breath),
        rz=math.radians(8.0 + 1.5 * sway),
    )
    pb_torso.keyframe_insert("rotation_quaternion", frame=frame)

    pb_head = arm.pose.bones["head"]
    pb_head.rotation_quaternion = world_rot_to_bone_quat(
        arm, "head", rx=math.radians(-4.0), rz=math.radians(-6.0)
    )
    pb_head.keyframe_insert("rotation_quaternion", frame=frame)

    pb_leg_l = arm.pose.bones["leg_l"]
    pb_leg_l.rotation_quaternion = world_rot_to_bone_quat(arm, "leg_l", rx=math.radians(12.0))
    pb_leg_l.keyframe_insert("rotation_quaternion", frame=frame)

    pb_leg_r = arm.pose.bones["leg_r"]
    pb_leg_r.rotation_quaternion = world_rot_to_bone_quat(arm, "leg_r", rx=math.radians(-12.0))
    pb_leg_r.keyframe_insert("rotation_quaternion", frame=frame)

    # Raised arms + slight recoil/aim micro-sway
    pb_arm_r = arm.pose.bones["arm_r"]
    pb_arm_r.rotation_quaternion = world_rot_to_bone_quat(
        arm,
        "arm_r",
        rx=math.radians(22.0 + 2.5 * breath),
        rz=math.radians(16.0 + 1.0 * sway),
    )
    pb_arm_r.keyframe_insert("rotation_quaternion", frame=frame)

    pb_arm_l = arm.pose.bones["arm_l"]
    pb_arm_l.rotation_quaternion = world_rot_to_bone_quat(
        arm,
        "arm_l",
        rx=math.radians(48.0 + 2.5 * breath),
        rz=math.radians(-22.0 + 1.0 * sway),
    )
    pb_arm_l.keyframe_insert("rotation_quaternion", frame=frame)


def main() -> int:
    argv = sys.argv[sys.argv.index("--") + 1 :] if "--" in sys.argv else []
    out_dir = argv[0] if argv else DEFAULT_OUT_DIR
    name = argv[1] if len(argv) > 1 else "soldier_rig"
    os.makedirs(out_dir, exist_ok=True)
    out_path = os.path.join(out_dir, f"{name}.glb")

    bpy.ops.wm.read_factory_settings(use_empty=True)
    bpy.context.scene.render.fps = FPS
    bpy.context.scene.frame_start = 0
    bpy.context.scene.frame_end = 30

    build_soldier()
    arm = build_armature()
    ob = join_parts(name, arm)

    d_idle, c_idle = add_nla_clip(arm, "idle", list(range(0, 31, 3)), key_pose_idle)
    d_walk, c_walk = add_nla_clip(arm, "walk", list(range(0, 31, 3)), key_pose_walk)
    d_run, c_run = add_nla_clip(arm, "run", list(range(0, 19, 3)), key_pose_run)
    d_aim, c_aim = add_nla_clip(arm, "aim", list(range(0, 25, 3)), key_pose_aim)

    bpy.ops.object.select_all(action="DESELECT")
    arm.select_set(True)
    ob.select_set(True)
    bpy.context.view_layer.objects.active = ob

    bpy.ops.export_scene.gltf(
        filepath=out_path,
        export_format="GLB",
        use_selection=True,
        export_yup=True,
        export_apply=False,
        export_normals=True,
        export_texcoords=True,
        export_vertex_color="NAME",
        export_vertex_color_name="Col",
        export_materials="NONE",
        export_skins=True,
        export_animations=True,
        export_animation_mode="NLA_TRACKS",
        export_merge_animation="NLA_TRACK",
        export_optimize_animation_size=False,
        export_anim_slide_to_zero=True,
    )

    me = ob.data
    me.calc_loop_triangles()
    tris = len(me.loop_triangles)
    verts = len(me.vertices)
    print(
        f"SOLDIER_RIG {name}: verts={verts} tris={tris} bones={len(BONE_SPECS)} "
        f"clips=[idle({d_idle:.3f}s,{c_idle}fc), walk({d_walk:.3f}s,{c_walk}fc), "
        f"run({d_run:.3f}s,{c_run}fc), aim({d_aim:.3f}s,{c_aim}fc)] "
        f"-> {out_path}"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
