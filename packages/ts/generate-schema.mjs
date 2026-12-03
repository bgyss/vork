import { compile } from 'json-schema-to-typescript';
import ts from 'typescript';

// Defaults and help annotations on a reference are not distinct TypeScript types
// (they would emit Visibility1, Render1, ...).
function sharedRefs(value) {
  if (!value || typeof value !== 'object') return;
  if (value.$ref) {
    for (const key of Object.keys(value)) {
      if (key !== '$ref' && key !== 'description') delete value[key];
    }
  }
  for (const child of Object.values(value)) sharedRefs(child);
}

export function uniqueDeclarations(types) {
  const source = ts.createSourceFile('schema.ts', types, ts.ScriptTarget.Latest, true);
  const declarations = new Map();
  for (const statement of source.statements) {
    if (!ts.isTypeAliasDeclaration(statement) && !ts.isInterfaceDeclaration(statement) &&
        !ts.isEnumDeclaration(statement)) continue;
    const name = statement.name.text;
    if (declarations.has(name)) throw new Error(`Duplicate TypeScript schema declaration: ${name}`);
    declarations.set(name, statement);
  }
  return declarations;
}

export async function generateSchemaTypes(schema) {
  const { $defs, $schema, $id, ...scene } = structuredClone(schema);
  // Compile all public roots against one set of definitions so shared references
  // produce one declaration. The wrapper only makes the roots reachable.
  const title = 'SdkSchema';
  const typeSchema = {
    $defs, $schema, $id, title,
    allOf: [scene, { $ref: '#/$defs/Profile' }, { $ref: '#/$defs/OutputDestination' }],
  };
  sharedRefs(typeSchema);
  const types = await compile(typeSchema, title, { bannerComment: '', additionalProperties: false });
  const banner = '/** Generated from vork-scene Rust input types. Run npm run generate; do not edit. */';
  return `${banner}\n\n${removeSchemaWrapper(types, title)}`;
}

export function removeSchemaWrapper(types, title) {
  const wrapper = uniqueDeclarations(types).get(title);
  if (!wrapper || !ts.isTypeAliasDeclaration(wrapper)) {
    throw new Error(`Expected a synthetic TypeScript type alias named ${title}`);
  }
  return (types.slice(0, wrapper.getFullStart()) + types.slice(wrapper.end)).trimStart();
}
