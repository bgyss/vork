import type { Scene, Clock } from '../schema.js';
import { resourceName } from '../assembly.js';

type Vector = [number, number, number];
export const POINT_COLUMNS = ['POSITION','velocity','id','age','life','width','color'] as const;
export const GRID_NAMES = ['density','temperature','fuel','velocity'] as const;
export interface Domain { origin: Vector; size: Vector; resolution: Vector }
export interface ProgramRef { program: string }
export type Source = ({node: string} | {buffer: string} | ProgramRef) & {rate?: number; velocity?: Vector};
export interface Options {
  name: string; dt?: Clock; gravity?: Vector; collider?: string | string[];
  domain?: Domain; source?: Source; wind?: Vector; turbulence?: number; drag?: number;
  force?: ProgramRef; seed?: number;
}

export function resolveInputs(scene: Scene, options: Options) {
  const {name} = options;
  resourceName(name, 'state');
  function require(ok: unknown, fix: string): asserts ok {
    if (!ok) throw new Error(`${name}: ${fix}`);
  }
  function vector(v: unknown, key: string) {
    require(Array.isArray(v) && v.length === 3 && Array.from(v).every(Number.isFinite),
      `give ${key} three finite numbers`);
  }
  const ref = (v: unknown) => typeof v === 'string' && v.trim().length > 0;
  const object = (v: unknown) => v !== null && typeof v === 'object' && !Array.isArray(v);
  const r = {dt: scene.simulation?.dt ?? '1/240', gravity: [0,-9.81,0] as Vector,
    wind: [0,0,0] as Vector, collider: [] as string[], turbulence: 0, drag: 0, seed: 1, ...options};
  require(Object.keys(options).every(k => ['name','dt','gravity','collider','domain','source','wind',
    'turbulence','drag','force','seed'].includes(k)), 'use the shared sim option names');
  require(typeof r.dt === 'string' ? /^[0-9]+\/[1-9][0-9]*$/.test(r.dt) && /[1-9]/.test(r.dt.split('/')[0]!)
    : Number.isFinite(r.dt) && r.dt > 0, 'give dt positive seconds or a positive fraction');
  vector(r.gravity, 'gravity');
  vector(r.wind, 'wind');
  for (const k of ['drag','turbulence'] as const)
    require(Number.isFinite(r[k]) && r[k] >= 0, `give ${k} a nonnegative finite strength`);
  require(Number.isInteger(r.seed) && r.seed >= 0 && r.seed <= 0xffffffff, 'give seed a u32');
  require(ref(r.collider) || Array.isArray(r.collider) && r.collider.every(ref),
    'give collider a node name or list of names');
  if ('domain' in r) {
    const d = r.domain;
    require(d && object(d) && Object.keys(d).length === 3, 'give domain origin, size and resolution');
    for (const k of ['origin','size','resolution'] as const) vector(d[k], 'domain.' + k);
    require(d.size.every(x => x > 0) && d.resolution.every(x => Number.isInteger(x) && x > 0),
      'give domain positive sizes and positive integer cell counts');
    const cells = d.size.map((s,i) => s / d.resolution[i]!);
    require(cells.every(c => c > 0 && Math.abs(c - cells[0]!) <= 1e-9 * Math.max(c, cells[0]!)),
      'adjust size or resolution for cubic cells');
  }
  if ('source' in r) {
    const s = r.source;
    require(s && object(s) && Object.keys(s).every(k => ['node','buffer','program','rate','velocity'].includes(k)),
      'give source one node, buffer or program and optional rate and velocity');
    const refs = Object.entries(s).filter(([k]) => ['node','buffer','program'].includes(k));
    require(refs.length === 1 && ref(refs[0]![1]), 'name exactly one source node, buffer or program');
    if ('rate' in s) require(Number.isFinite(s.rate) && s.rate! >= 0, 'give source.rate a nonnegative finite rate');
    if ('velocity' in s) vector(s.velocity, 'source.velocity');
  }
  if ('force' in r) require(r.force && object(r.force) && Object.keys(r.force).length === 1 && ref(r.force.program),
    'give force a program name');
  return r;
}
