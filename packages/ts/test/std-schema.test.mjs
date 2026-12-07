import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {test} from 'node:test';
import Ajv2020 from 'ajv/dist/2020.js';

const schema = JSON.parse(readFileSync(new URL('../scene.schema.json', import.meta.url)));
const ajv = new Ajv2020({strict:false, validateFormats:false});
const validate = ajv.compile(schema);
const scene = geometry => ({version:2, geometry:{g:geometry}, nodes:[{type:'camera'},{type:'mesh',geometry:'g'}]});

test('editor schema accepts buffer geometry and authoring builders', () => {
  assert.equal(validate(scene({attributes:{POSITION:{type:'vec3',data:[[0,0,0],[1,0,0],[0,1,0]]}}})),true);
  for (const std of ['box','sphere','grid','cylinder','cone','torus','capsule','revolve','rounded_box','text','extrude','sweep'])
    assert.equal(validate(scene({std})),true);
});

test('editor schema validates the bundled starter', () => {
  const starter = JSON.parse(readFileSync(new URL('../../../crates/vork-scene/src/starter.json', import.meta.url)));
  assert.equal(validate(starter), true, JSON.stringify(validate.errors));
  assert.equal(validate(scene({std:42})), false);
  assert.equal(validate(scene({std:'rounded_box',name:'forbidden'})), false);
});

test('editor schema validates representative public examples', () => {
  for (const file of [
    '../../../examples/first-scene.json',
    '../../../examples/quickstart/camera-move.json',
    '../../../examples/quickstart/lower-third.json',
    '../../../examples/quickstart/rigid-drop.json',
    '../../../examples/quickstart/striped-surface.json',
  ]) {
    const value = JSON.parse(readFileSync(new URL(file, import.meta.url)));
    assert.equal(validate(value), true, `${file}: ${JSON.stringify(validate.errors)}`);
  }
});

test('editor schema accepts BB107 dense binary storage and rejects mixed sources', () => {
  const value=JSON.parse(readFileSync(new URL('../../../crates/vork-render/tests/fixtures/bb107/written.json',import.meta.url)));
  assert.equal(validate(value),true,JSON.stringify(validate.errors));
  delete value.buffers.field.count;
  assert.equal(validate(value),true,JSON.stringify(validate.errors));
  value.buffers.field.data=[0];
  assert.equal(validate(value),false);
  delete value.buffers.field.data;
  value.buffers.field.grid='density';
  assert.equal(validate(value),false);
});
