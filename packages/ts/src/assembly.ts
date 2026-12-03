import type { Scene, Node } from './schema.js';

export type Fragment = Pick<Partial<Scene>, 'nodes'|'geometry'|'buffers'|'programs'|'images'|'materials'>;
export interface BuildResult {
  added: Partial<Record<keyof Fragment, string[]>>;
  take?: unknown;
}

export function resourceName(name: string, local: string): string {
  for (const part of [name, local]) {
    if (typeof part !== 'string' || !part.trim() || /[./]/.test(part))
      throw new Error(`${name}: supply nonempty name components without / or .`);
  }
  return `${name}_${local}`;
}

function nodeNames(nodes: Node[], name: string): string[] {
  if (!Array.isArray(nodes)) throw new Error(`${name}: supply nodes as a list`);
  return nodes.flatMap(node => {
    if (!node || typeof node !== 'object') throw new Error(`${name}: supply each node as an object`);
    return [node.name ?? '', ...nodeNames(node.children ?? [], name)];
  });
}

export function assemble(scene: Scene, name: string, fragment: Fragment): BuildResult {
  const prefix = resourceName(name, '_').slice(0, -1);
  const added: BuildResult['added'] = {};
  for (const kind of Object.keys(fragment) as (keyof Fragment)[]) {
    if (!['nodes','geometry','buffers','programs','images','materials'].includes(kind))
      throw new Error(`${name}: add named scene resources`);
    const entries = fragment[kind];
    if (kind !== 'nodes' && (!entries || typeof entries !== 'object' || Array.isArray(entries)))
      throw new Error(`${name}: supply a name-to-resource map for ${kind}`);
    const names = kind === 'nodes' ? nodeNames(fragment.nodes!, name) : Object.keys(fragment[kind]!);
    const existing = new Set(kind === 'nodes' ? nodeNames(scene.nodes, name) : Object.keys(scene[kind] ?? {}));
    if (names.some(n => typeof n !== 'string' || !n.startsWith(prefix) || n === prefix || /[./]/.test(n)))
      throw new Error(`${name}: give every ${kind} entry a name under ${prefix}`);
    if (names.some(n => existing.has(n)) || new Set(names).size !== names.length)
      throw new Error(`${name}: duplicate ${kind} name; choose a distinct name`);
    added[kind] = names;
  }
  for (const kind of Object.keys(added) as (keyof Fragment)[]) {
    if (kind === 'nodes') {
      for (const node of fragment.nodes!) scene.nodes.push(node);
    } else {
      Object.assign(scene[kind] ??= {}, fragment[kind]);
    }
  }
  return {added};
}
