import copy
import unittest

import vork
from vork.sim.contract import _resolve_inputs
from vork.assembly import assemble, resource_name


class LibraryCore(unittest.TestCase):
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
        scene = {'version': 2, 'nodes': [], 'simulation': {'dt': '1/120'}}
        opts = _resolve_inputs(scene, name='dust', domain={'size': [1, 2, 1],
            'resolution': [8, 16, 8], 'origin': [0, 0, 0]}, source={'buffer': 'points', 'rate': 0},
            collider=['floor'], force={'program': 'gust'})
        self.assertEqual((opts['dt'], opts['gravity'], opts['seed']), ('1/120', [0, -9.81, 0], 1))
        for invalid in [{'dt': '1/0'}, {'source': {'buffer': 'b', 'node': 'n'}}, {'gravity': 9},
                        {'domain': dict(opts['domain'], resolution=[8, 8, 8])}, {'seed': -1},
                        {'force': {}}, {'collider': [1]}, {'drag': float('nan')}]:
            with self.subTest(invalid=invalid), self.assertRaisesRegex(ValueError, 'dust:'):
                _resolve_inputs(scene, name='dust', **invalid)
