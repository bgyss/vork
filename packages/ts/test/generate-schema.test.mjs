import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { generateSchemaTypes, removeSchemaWrapper, uniqueDeclarations } from '../generate-schema.mjs';

test('scene FPS uses Time and profiles omit delivery fields', async () => {
  const schema = JSON.parse(readFileSync(new URL('../scene.schema.json', import.meta.url), 'utf8'));
  const types = await generateSchemaTypes(schema);
  assert.equal(types.match(/^export type Time = number \| string;$/gm)?.length, 1);
  const declarations = uniqueDeclarations(types);
  const render = declarations.get('Render');
  const profile = declarations.get('ProfileFile');
  const fps = render.members.find(member => member.name.getText() === 'fps');
  assert.ok(fps.questionToken);
  assert.equal(fps.type.getText(), 'Time');
  assert.ok(profile.members.every(member => !['fps', 'resolution'].includes(member.name.getText())));
});

test('the schema generator rejects duplicate declarations even when they match', () => {
  assert.throws(
    () => uniqueDeclarations('export type Time = number | string;\nexport type Time = number | string;'),
    /Duplicate TypeScript schema declaration: Time/,
  );
});

test('removing the wrapper preserves declarations on both sides', () => {
  const before = 'export type Time = number | string;';
  const after = '/** The render settings. */\nexport interface Render { fps?: Time; }\n';
  const wrapper = '/** Synthetic roots. */\nexport type SdkSchema = Render;';
  assert.equal(removeSchemaWrapper(`${before}\n\n${wrapper}\n\n${after}`, 'SdkSchema'),
    `${before}\n\n${after}`);
  assert.throws(() => removeSchemaWrapper('export interface SdkSchema {}', 'SdkSchema'),
    /Expected a synthetic TypeScript type alias/);
});
