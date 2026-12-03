"""Write a self-contained, one-second rain study to stdout."""
import json
import random

rng = random.Random(831)
positions = [
    [round(rng.uniform(-0.39, 0.39), 4), round(rng.uniform(-0.67, 0.67), 4),
     round(rng.uniform(-0.26, -0.12), 4)]
    for _ in range(220)
]
scene = {
    "version": 2,
    "render": {"resolution": [640, 360], "camera": "camera", "fps": 24,
               "duration": 1, "motion_blur": {"shutter": 0.5},
               "background": [0.012, 0.018, 0.03]},
    "composition": {"space": "3d"},
    "materials": {
        "glass": {"inputs": {"transmission_weight": 1, "geometry_thin_walled": True,
                             "specular_roughness": 0}},
        "rain": {"inputs": {"base_weight": 0, "specular_weight": 0,
                            "emission_color": [0.52, 0.7, 1], "emission_luminance": 1}},
    },
    "nodes": [
        {"name": "camera", "type": "camera", "translation": [0, 0, 0.7],
         "material": {"program": "std/camera", "inputs": {"lens": 50, "sensor_width": 36,
                      "use_dof": True, "focus_distance": 0.68, "aperture_fstop": 4}}},
        {"name": "pane", "type": "mesh", "translation": [0, 0, -0.095],
         "rotation": [0.7071068, 0, 0, 0.7071068], "materials": ["glass"],
         "geometry": {"std": "grid", "size": [1.2, 0.8]}},
        {"name": "drops", "type": "mesh", "materials": ["rain"],
         "rotation": [0, 0, 0.0555, 0.99846],
         "geometry": {"std": "box", "size": [0.00075, 0.012, 0.00075]},
         "instances": {"attributes": {"TRANSLATION": {"type": "vec3", "data": positions}}}},
    ],
    "animation": [{"name": "fall", "tracks": [{"path": ["nodes", "drops", "translation"],
                   "keys": [[0, [-0.05, 0.45, 0]], [1, [0.05, -0.45, 0]]]}]}],
}
print(json.dumps(scene))
