import copy
import tempfile
import unittest

import vork
import json
from pathlib import Path
from vork._assembly import assemble, resource_name


class LibraryCore(unittest.TestCase):
    def test_geo_reads_saved_operands_and_adds_to_live_scene(self):
        scene = {'version': 2, 'nodes': [], 'geometry': {'box': {'std': 'box'}}}
        with tempfile.TemporaryDirectory() as directory:
            snapshot = vork.write_scene(scene, Path(directory) / 'snapshot.json')
            # This resource belongs to the live scene and cannot be sent as JSON.
            unrelated = {'data': object()}
            scene['buffers'] = {'unrelated': unrelated}
            result = vork.geo.bevel(scene, 'soft', input='box', width=0.1, scene_path=snapshot)
            self.assertEqual(result['added']['geometry'], ['soft_mesh'])
            self.assertIn('soft_mesh', scene['geometry'])
            self.assertIs(scene['buffers']['unrelated'], unrelated)
            self.assertIn('hill_mesh', vork.geo.terrain(scene, 'hill',
                          height=[[0, 0], [0, 1]], spacing=1)['added']['geometry'])

    def test_assembly(self):
        scene = {'version': 2, 'nodes': []}
        for name in ['hill', 'island']:
            key = resource_name(name, 'height')
            self.assertEqual(key, name + '_height')
            fragment = {'buffers': {key: {'type': 'f32', 'data': [1]}},
                        'nodes': [{'name': key, 'type': 'node'}]}
            self.assertEqual(assemble(scene, name, fragment)['added'], {'buffers': [key], 'nodes': [key]})
        before = copy.deepcopy(scene)
        with self.assertRaisesRegex(ValueError, 'island: duplicate nodes'):
            assemble(scene, 'island', {'buffers': {'island_new': {}}, 'nodes': fragment['nodes']})
        self.assertEqual(scene, before)
        self.assertTrue(vork.geo)
        self.assertFalse(hasattr(vork.sim, 'validate'))
        for bad in ['a.b', 'a/b']:
            with self.assertRaises(ValueError):
                resource_name(bad, 'height')
            with self.assertRaises(ValueError):
                resource_name('hill', bad)
            with self.assertRaises(ValueError):
                assemble(scene, 'hill', {'nodes': [{'name': 'hill_' + bad}]})

    def test_contract(self):
        cases = Path(__file__).resolve().parents[2] / 'libraries/sim/smoke/contract-cases.json'
        for i, case in enumerate(json.loads(cases.read_text())):
            scene = {'version': 2, 'nodes': []} | case.get('scene', {})
            with self.subTest(case=case):
                options = dict(name='gas' + str(i), **case['options'])
                if 'error' in case:
                    with self.assertRaisesRegex(ValueError, case['error']):
                        vork.sim.smoke(scene, **options)
                else:
                    result = vork.sim.smoke(scene, **options)
                    self.assertIn(options['name'] + '_density', result['added']['buffers'])
                    self.assertEqual(scene['simulation']['t0'], 0)
                    if 'steps' in case:
                        expected = [options['name'] + '_' + step for step in case['steps']]
                        self.assertEqual(scene['simulation']['steps'][:len(expected)], expected)
