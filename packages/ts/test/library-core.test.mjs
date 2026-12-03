import test from 'node:test';
import assert from 'node:assert/strict';
import {geo, sim} from '../dist/index.js';
import {resolveInputs} from '../dist/sim/contract.js';
import {assemble, resourceName} from '../dist/assembly.js';

test('two builders coexist and a late collision rolls back the whole addition', () => {
  assert.ok(geo);
  assert.equal('validate' in sim || 'resolveInputs' in sim, false);
  for (const bad of ['a.b', 'a/b']) {
    assert.throws(() => resourceName(bad, 'height'));
    assert.throws(() => resourceName('hill', bad));
    assert.throws(() => assemble({nodes:[]}, 'hill', {nodes:[{name:'hill_' + bad}]}));
  }
  const scene = {version: 2, nodes: []};
  for (const name of ['hill', 'island']) {
    const key = resourceName(name, 'height');
    assert.equal(key, name + '_height');
    assert.deepEqual(assemble(scene, name, {buffers: {[key]: {type:'f32', data:[1]}},
      nodes: [{name:key, type:'node'}]}).added, {buffers:[key], nodes:[key]});
  }
  const before = structuredClone(scene);
  assert.throws(() => assemble(scene, 'island', {buffers:{'island_new':{}},
    nodes:[{name:'island_height'}]}), /island: duplicate nodes/);
  assert.deepEqual(scene, before);
});

test('shared options preserve scene clock and reject invalid inputs with the node name', () => {
  const scene = {nodes: [], version: 2, simulation: {dt:'1/120'}};
  const domain = {size:[1,2,1], resolution:[8,16,8], origin:[0,0,0]};
  const opts = resolveInputs(scene, {name:'dust', domain, source:{buffer:'points', rate:0},
    collider:['floor'], force:{program:'gust'}});
  assert.deepEqual([opts.dt, opts.gravity, opts.seed], ['1/120', [0,-9.81,0], 1]);
  for (const invalid of [{dt:'1/0'}, {source:{buffer:'b',node:'n'}}, {gravity:9},
    {domain:{...domain,resolution:[8,8,8]}}, {seed:-1}, {force:{}}, {collider:[1]}, {drag:NaN}])
    assert.throws(() => resolveInputs(scene, {name:'dust', ...invalid}), /dust:/);
});
