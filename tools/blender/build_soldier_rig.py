"""Procedural rigged soldier generator (headless Blender -> single GLB with 3 clips).

Usage (headless only):
  blender --background --python tools/blender/build_soldier_rig.py -- [out_dir] [name]
Defaults:
  out_dir = assets/soldier
  name    = soldier_rig

Builds a 1.79 m infantryman matching `build_soldier.py` proportions and palette:
- Origin at bottom center (z = 0 ground, +Y forward, Blender +Z up -> glTF +Y up).
- Single mesh, single primitive, vertex color layer "Col" (sky-exposure AO), normals.
- 7 bones: hips, torso, head, arm_l, arm_r, leg_l, leg_r (600-2000 triangles).
- 3 cyclic NLA clips exported at 30 fps with LINEAR interpolation:
  * idle (1.000s loop): subtle breathing + weight shift + head scan
  * walk (1.000s loop): alternating leg stride + opposing arm swing + hip bob
  * aim  (0.800s loop): raised weapon stance + steady chest/aim sway
"""

import math
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import bpy  # noqa: E402
from mathutils import Euler, Matrix, Vector  # noqa: E402

from build_city_kit import (  # noqa: E402
    Part,
    _ao,
    add_quad_n,
    box_project_uv,
    exposure_ao,
)
from build_soldier import (  # noqa: E402
    ARMOUR,
    ARMOUR_LIGHT,
    BOOT,
    FATIGUE,
    FATIGUE_DARK,
    FLOOR_H,
    GUNMETAL,
    HELMET,
    SKIN,
    WEBBING,
    WOOD,
)

def _brighten(col, k):
    """Palette readability lift for the in-engine rig (linear RGB, clamped).

    The original `build_soldier.py` palette was tuned for a dusty, sunlit town;
    in the engine at street level + shade it reads as a near-black silhouette
    (see PROGRESS 2026-12-18 batch 17).  We keep the same hue family and only
    lift the values so the uniform/armour/helmet stay distinguishable.
    """
    return [min(1.0, float(v) * k) for v in col[:3]]


# Local palette (overrides the imported names for this generator only).
FATIGUE = _brighten(FATIGUE, 1.55)
FATIGUE_DARK = _brighten(FATIGUE_DARK, 1.55)
ARMOUR = _brighten(ARMOUR, 1.65)
ARMOUR_LIGHT = _brighten(ARMOUR_LIGHT, 1.6)
HELMET = _brighten(HELMET, 1.6)
WEBBING = _brighten(WEBBING, 1.5)
SKIN = _brighten(SKIN, 1.2)
BOOT = _brighten(BOOT, 1.35)
GUNMETAL = _brighten(GUNMETAL, 1.4)
WOOD = _brighten(WOOD, 1.4)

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


class RiggedPart(Part):
    """Part buffer that also records the owning bone name for each added vertex."""

    def __init__(self, name):
        super().__init__(name)
        self.vert_bones = []
        self._active_bone = "hips"

    def set_bone(self, bone_name):
        self._active_bone = bone_name

    def add_quad_v(self, a, b, c, d, cols):
        super().add_quad_v(a, b, c, d, cols)
        self.vert_bones.extend((self._active_bone,) * 4)


def sbox(part, centre, size, col, ao_top=1.0, under_ao=0.42):
    cx, cy, cz = centre
    hx, hy, hz = size[0] * 0.5, size[1] * 0.5, size[2] * 0.5
    lo, hi = cz - hz, cz + hz
    k_side = _ao(col, exposure_ao((lo + hi) * 0.5, FLOOR_H))
    k_top = _ao(col, exposure_ao(hi, FLOOR_H) * ao_top)
    k_bot = _ao(col, exposure_ao(lo, FLOOR_H) * under_ao)
    a = (cx - hx, cy - hy, lo)
    b = (cx + hx, cy - hy, lo)
    c = (cx + hx, cy + hy, lo)
    d = (cx - hx, cy + hy, lo)
    e = (cx - hx, cy - hy, hi)
    f = (cx + hx, cy - hy, hi)
    g = (cx + hx, cy + hy, hi)
    h = (cx - hx, cy + hy, hi)
    four = (k_side, k_side, k_side, k_side)
    add_quad_n(part, a, b, c, d, (k_bot,) * 4, (0.0, 0.0, -1.0))
    add_quad_n(part, e, f, g, h, (k_top,) * 4, (0.0, 0.0, 1.0))
    add_quad_n(part, a, b, f, e, four, (0.0, -1.0, 0.0))
    add_quad_n(part, b, c, g, f, four, (1.0, 0.0, 0.0))
    add_quad_n(part, c, d, h, g, four, (0.0, 1.0, 0.0))
    add_quad_n(part, d, a, e, h, four, (-1.0, 0.0, 0.0))


def tilted_box(part, pivot, pitch_rad, offset_centre, size, col, ao_top=1.0, under_ao=0.42):
    """Axis-aligned box rotated around local X at `pivot`."""
    rot = Euler((pitch_rad, 0.0, 0.0), "XYZ").to_matrix()
    ox, oy, oz = offset_centre
    hx, hy, hz = size[0] * 0.5, size[1] * 0.5, size[2] * 0.5
    px, py, pz = pivot

    def xform(dx, dy, dz):
        v = rot @ Vector((ox + dx, oy + dy, oz + dz))
        return (px + v.x, py + v.y, pz + v.z)

    def nform(nx, ny, nz):
        n = rot @ Vector((nx, ny, nz))
        return (n.x, n.y, n.z)

    cz_world = pz + (rot @ Vector((ox, oy, oz))).z
    lo_z = cz_world - hz
    hi_z = cz_world + hz
    k_side = _ao(col, exposure_ao(cz_world, FLOOR_H))
    k_top = _ao(col, exposure_ao(hi_z, FLOOR_H) * ao_top)
    k_bot = _ao(col, exposure_ao(lo_z, FLOOR_H) * under_ao)
    a = xform(-hx, -hy, -hz)
    b = xform(hx, -hy, -hz)
    c = xform(hx, hy, -hz)
    d = xform(-hx, hy, -hz)
    e = xform(-hx, -hy, hz)
    f = xform(hx, -hy, hz)
    g = xform(hx, hy, hz)
    h = xform(-hx, hy, hz)
    four = (k_side, k_side, k_side, k_side)
    add_quad_n(part, a, b, c, d, (k_bot,) * 4, nform(0.0, 0.0, -1.0))
    add_quad_n(part, e, f, g, h, (k_top,) * 4, nform(0.0, 0.0, 1.0))
    add_quad_n(part, a, b, f, e, four, nform(0.0, -1.0, 0.0))
    add_quad_n(part, b, c, g, f, four, nform(1.0, 0.0, 0.0))
    add_quad_n(part, c, d, h, g, four, nform(0.0, 1.0, 0.0))
    add_quad_n(part, d, a, e, h, four, nform(-1.0, 0.0, 0.0))


def limb(part, p0, p1, r0, r1, col, seg=8, mid=0.5):
    p0 = list(map(float, p0))
    p1 = list(map(float, p1))
    d = [p1[i] - p0[i] for i in range(3)]
    ln = math.sqrt(sum(v * v for v in d)) or 1e-6
    d = [v / ln for v in d]
    up = (0.0, 0.0, 1.0) if abs(d[2]) < 0.9 else (1.0, 0.0, 0.0)
    u = [
        d[1] * up[2] - d[2] * up[1],
        d[2] * up[0] - d[0] * up[2],
        d[0] * up[1] - d[1] * up[0],
    ]
    ul = math.sqrt(sum(v * v for v in u)) or 1e-6
    u = [v / ul for v in u]
    v = [
        d[1] * u[2] - d[2] * u[1],
        d[2] * u[0] - d[0] * u[2],
        d[0] * u[1] - d[1] * u[0],
    ]

    steps = ((0.0, r0), (mid, (r0 + r1) * 0.5), (1.0, r1))
    rings = []
    for t, r in steps:
        c = [p0[i] + d[i] * ln * t for i in range(3)]
        ring = []
        for i in range(seg):
            a = 2.0 * math.pi * (i + 0.5) / seg
            ring.append(
                (
                    c[0] + (u[0] * math.cos(a) + v[0] * math.sin(a)) * r,
                    c[1] + (u[1] * math.cos(a) + v[1] * math.sin(a)) * r,
                    c[2] + (u[2] * math.cos(a) + v[2] * math.sin(a)) * r,
                )
            )
        rings.append(ring)

    for k in range(len(rings) - 1):
        lo, hi = rings[k], rings[k + 1]
        for i in range(seg):
            j = (i + 1) % seg
            a = 2.0 * math.pi * (i + 1.0) / seg
            n = (
                u[0] * math.cos(a) + v[0] * math.sin(a),
                u[1] * math.cos(a) + v[1] * math.sin(a),
                u[2] * math.cos(a) + v[2] * math.sin(a),
            )
            k0 = exposure_ao(lo[i][2], FLOOR_H)
            k1 = exposure_ao(hi[i][2], FLOOR_H)
            c = _ao(col, (k0 + k1) * 0.5)
            add_quad_n(part, lo[i], lo[j], hi[j], hi[i], (c, c, c, c), n)


def build_soldier_part(name="soldier_rig"):
    p = RiggedPart(name)

    # Legs (bound individually to leg_l / leg_r; bottom strictly at z=0.0)
    for side, bname in ((-1.0, "leg_l"), (1.0, "leg_r")):
        p.set_bone(bname)
        x = side * 0.105
        sbox(p, (x, 0.040, 0.040), (0.100, 0.260, 0.080), BOOT, ao_top=0.58)
        limb(p, (x, 0.0, 0.070), (x, 0.005, 0.140), 0.052, 0.058, BOOT, seg=8)
        limb(p, (x, 0.005, 0.130), (x, 0.010, 0.500), 0.058, 0.066, FATIGUE, seg=8)
        sbox(p, (x, 0.058, 0.505), (0.130, 0.070, 0.105), ARMOUR, ao_top=0.82)
        limb(p, (x, 0.010, 0.490), (x, 0.0, 0.920), 0.086, 0.072, FATIGUE, seg=8)

    # Pelvis / hips
    p.set_bone("hips")
    sbox(p, (0.0, 0.0, 0.995), (0.310, 0.230, 0.170), FATIGUE_DARK, ao_top=0.88)
    sbox(p, (0.0, 0.125, 1.035), (0.260, 0.035, 0.060), WEBBING, ao_top=0.92)

    # Torso + armour vest + pouches + tactical pack
    p.set_bone("torso")
    sbox(p, (0.0, 0.0, 1.300), (0.400, 0.250, 0.340), FATIGUE, ao_top=0.97)
    sbox(p, (0.0, 0.005, 1.390), (0.450, 0.310, 0.200), ARMOUR, ao_top=1.0)
    sbox(p, (0.0, 0.005, 1.220), (0.355, 0.295, 0.160), ARMOUR, ao_top=0.96)
    sbox(p, (0.0, 0.168, 1.295), (0.300, 0.045, 0.245), ARMOUR_LIGHT, ao_top=1.0)
    sbox(p, (0.0, -0.175, 1.310), (0.280, 0.100, 0.310), ARMOUR, ao_top=0.92)
    for dx in (-0.125, 0.0, 0.125):
        sbox(p, (dx, 0.195, 1.175), (0.105, 0.052, 0.125), WEBBING, ao_top=0.94)
    for side in (-1.0, 1.0):
        sbox(p, (side * 0.150, 0.0, 1.490), (0.085, 0.285, 0.058), ARMOUR_LIGHT, ao_top=1.0)

    # Head + helmet + goggles
    p.set_bone("head")
    limb(p, (0.0, 0.0, 1.500), (0.0, 0.0, 1.595), 0.056, 0.056, SKIN, seg=8)
    limb(p, (0.0, 0.005, 1.552), (0.0, 0.005, 1.782), 0.074, 0.082, SKIN, seg=8, mid=0.35)
    sbox(p, (0.0, 0.104, 1.716), (0.150, 0.032, 0.044), ARMOUR, ao_top=0.55)
    limb(p, (0.0, 0.008, 1.735), (0.0, 0.008, 1.840), 0.100, 0.086, HELMET, seg=8)

    # Left arm: neutral forward-angled swing pose clear of torso/hip
    p.set_bone("arm_l")
    lsx, lsz = -0.238, 1.445
    lex, ley, lez = -0.250, 0.045, 1.185
    lwx, lwy, lwz = -0.245, 0.115, 0.945
    limb(p, (-0.155, 0.0, 1.440), (lsx, 0.0, 1.400), 0.086, 0.072, FATIGUE, seg=8)
    limb(p, (lsx, 0.0, lsz), (lex, ley, lez), 0.062, 0.050, FATIGUE, seg=8)
    limb(p, (lex, ley, lez), (lwx, lwy, lwz), 0.050, 0.042, FATIGUE, seg=8)
    sbox(p, (lwx, lwy, lwz - 0.035), (0.075, 0.085, 0.080), BOOT, ao_top=0.75)

    # Right arm + carried compact AK-12 rifle (tilted slightly down at rest so walk clears leg)
    p.set_bone("arm_r")
    rsx, rsz = 0.238, 1.445
    rex, rey, rez = 0.248, 0.035, 1.190
    rwx, rwy, rwz = 0.235, 0.215, 1.075
    limb(p, (0.155, 0.0, 1.440), (rsx, 0.0, 1.400), 0.086, 0.072, FATIGUE, seg=8)
    limb(p, (rsx, 0.0, rsz), (rex, rey, rez), 0.062, 0.050, FATIGUE, seg=8)
    limb(p, (rex, rey, rez), (rwx, rwy, rwz), 0.050, 0.042, FATIGUE, seg=8)
    sbox(p, (rwx, rwy, rwz - 0.025), (0.075, 0.085, 0.080), BOOT, ao_top=0.75)

    rifle_pivot = (rwx, rwy, rwz)
    rifle_pitch = math.radians(-18.0)
    tilted_box(p, rifle_pivot, rifle_pitch, (0.0, 0.08, 0.03), (0.070, 0.560, 0.095), GUNMETAL, ao_top=0.92)
    tilted_box(p, rifle_pivot, rifle_pitch, (0.0, -0.22, 0.02), (0.058, 0.220, 0.115), WOOD, ao_top=0.90)
    tilted_box(p, rifle_pivot, rifle_pitch, (0.0, 0.41, 0.04), (0.036, 0.200, 0.048), GUNMETAL, ao_top=0.95)
    tilted_box(p, rifle_pivot, rifle_pitch, (0.0, 0.05, -0.07), (0.052, 0.130, 0.125), GUNMETAL, ao_top=0.80)
    tilted_box(p, rifle_pivot, rifle_pitch, (0.0, 0.16, 0.105), (0.042, 0.190, 0.042), GUNMETAL, ao_top=0.98)

    return p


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


def build_mesh(part, arm):
    me = bpy.data.meshes.new(part.name)
    me.from_pydata(part.verts, [], part.tris)
    me.validate()
    me.update()
    for poly in me.polygons:
        poly.use_smooth = False
    ca = me.color_attributes.new(name="Col", type="BYTE_COLOR", domain="POINT")
    for i, c in enumerate(part.colour):
        ca.data[i].color = (c[0], c[1], c[2], 1.0)
    box_project_uv(me)

    ob = bpy.data.objects.new(part.name, me)
    bpy.context.collection.objects.link(ob)

    groups = {bname: ob.vertex_groups.new(name=bname) for bname, _, _, _ in BONE_SPECS}
    buckets = {bname: [] for bname, _, _, _ in BONE_SPECS}
    for vi, bname in enumerate(part.vert_bones):
        buckets[bname].append(vi)
    for bname, vis in buckets.items():
        if vis:
            groups[bname].add(vis, 1.0, "REPLACE")

    ob.parent = arm
    mod = ob.modifiers.new("Armature", "ARMATURE")
    mod.object = arm
    return ob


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

    part = build_soldier_part(name)
    arm = build_armature()
    ob = build_mesh(part, arm)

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
